package creator

import (
	"context"
	"crypto/tls"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net"
	"net/url"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"fracture.local/relay/netenv"
	"fracture.local/relay/providers/webrtc_signaling"
	"github.com/google/uuid"
	"github.com/kulikov0/headless-client"
	"github.com/kulikov0/headless-client/webrtc"
	"github.com/kulikov0/headless-client/websocket"
	"github.com/pion/rtp"
	"github.com/pion/rtp/codecs"
	"whitelist-bypass/relay/common"
	"whitelist-bypass/relay/pion"
	joiner "whitelist-bypass/relay/pion/headless-joiner-common"
	tmapi "whitelist-bypass/relay/telemost"
	"whitelist-bypass/relay/tunnel"
	"whitelist-bypass/relay/tunnel/rtc"
)

const (
	defaultCreatorAppVersion = "211.2.0"
	defaultCreatorSDKVersion = "5.28.0"
)

// CreatorConfig configures Fracture's fixed-backend mTLS Telemost creator service.
type CreatorConfig struct {
	BackendAddr         string   `json:"backend_addr"`
	RoomURI             string   `json:"room_uri,omitempty"`
	CookieString        string   `json:"cookie_string,omitempty"`
	CookiesPath         string   `json:"cookies_path,omitempty"`
	CreatorCertPEM      string   `json:"creator_cert_pem,omitempty"`
	CreatorKeyPEM       string   `json:"creator_key_pem,omitempty"`
	CreatorCertPath     string   `json:"creator_cert_path,omitempty"`
	CreatorKeyPath      string   `json:"creator_key_path,omitempty"`
	ClientCAPEM         string   `json:"client_ca_pem,omitempty"`
	ClientCAPath        string   `json:"client_ca_path,omitempty"`
	AllowedClientSPKIs  []string `json:"allowed_client_spki_sha256,omitempty"`
	RevokedSPKIs        []string `json:"revoked_spki_sha256,omitempty"`
	RevokedSerialsHex   []string `json:"revoked_serials_hex,omitempty"`
	AllowedDisplayNames []string `json:"allowed_display_names,omitempty"`
	GuestOnly           bool     `json:"guest_only,omitempty"`
	PublishSilentAudio  bool     `json:"publish_silent_audio,omitempty"`
	EnforceSinglePeer   bool     `json:"enforce_single_peer,omitempty"`
	MaxLifetimeSeconds  int      `json:"max_lifetime_seconds,omitempty"`
	AppVersion          string   `json:"app_version,omitempty"`
	SDKVersion          string   `json:"sdk_version,omitempty"`
	RoomOutputPath      string   `json:"room_output_path,omitempty"`
}

// Validate checks that CreatorConfig specifies a valid fixed loopback backend and mTLS ACL.
func (c *CreatorConfig) Validate() (*tls.Config, string, error) {
	if c == nil {
		return nil, "", errors.New("creator config is nil")
	}
	host, port, err := net.SplitHostPort(strings.TrimSpace(c.BackendAddr))
	if err != nil || port == "" {
		return nil, "", errors.New("backend_addr must be host:port")
	}
	ip := net.ParseIP(host)
	if ip == nil || !ip.IsLoopback() {
		return nil, "", errors.New("backend_addr must be a loopback IP")
	}

	certPEM := c.CreatorCertPEM
	if certPEM == "" && c.CreatorCertPath != "" {
		b, err := os.ReadFile(c.CreatorCertPath)
		if err != nil {
			return nil, "", fmt.Errorf("read creator cert: %w", err)
		}
		certPEM = string(b)
	}
	keyPEM := c.CreatorKeyPEM
	if keyPEM == "" && c.CreatorKeyPath != "" {
		b, err := os.ReadFile(c.CreatorKeyPath)
		if err != nil {
			return nil, "", fmt.Errorf("read creator key: %w", err)
		}
		keyPEM = string(b)
	}
	creatorCert, err := tls.X509KeyPair([]byte(certPEM), []byte(keyPEM))
	if err != nil {
		return nil, "", fmt.Errorf("load creator cert/key: %w", err)
	}

	caPEM := c.ClientCAPEM
	if caPEM == "" && c.ClientCAPath != "" {
		b, err := os.ReadFile(c.ClientCAPath)
		if err != nil {
			return nil, "", fmt.Errorf("read client ca: %w", err)
		}
		caPEM = string(b)
	}

	serverTLS, err := webrtcsignaling.CreatorTLSConfig(creatorCert, webrtcsignaling.CreatorACL{
		ClientCAPEM:        caPEM,
		AllowedClientSPKIs: c.AllowedClientSPKIs,
		RevokedSPKIs:       c.RevokedSPKIs,
		RevokedSerialsHex:  c.RevokedSerialsHex,
	})
	if err != nil {
		return nil, "", err
	}

	if c.MaxLifetimeSeconds < 0 {
		return nil, "", errors.New("max_lifetime_seconds must be non-negative")
	}
	if c.PublishSilentAudio && !c.GuestOnly {
		return nil, "", errors.New("publish_silent_audio requires guest_only mode")
	}
	trimmedRoom := strings.TrimSpace(c.RoomURI)
	if c.GuestOnly {
		if c.EnforceSinglePeer {
			return nil, "", errors.New("enforce_single_peer cannot be used in guest_only mode")
		}
		if err := webrtcsignaling.ValidateRoomURI(trimmedRoom); err != nil {
			return nil, "", err
		}
	} else if trimmedRoom != "" {
		if err := webrtcsignaling.ValidateRoomURI(trimmedRoom); err != nil {
			return nil, "", err
		}
	}

	cookieStr := strings.TrimSpace(c.CookieString)
	if cookieStr == "" && c.CookiesPath != "" {
		cookieStr = strings.TrimSpace(common.LoadCookies(c.CookiesPath))
	}
	if !c.GuestOnly && (cookieStr == "" || common.CookieValue(cookieStr, "Session_id") == "") {
		return nil, "", errors.New("explicit WebRTC session cookies with Session_id are required")
	}

	return serverTLS, cookieStr, nil
}

func redactCreatorError(err error, markers ...string) error {
	if err == nil {
		return nil
	}
	var ue *url.Error
	if errors.As(err, &ue) && ue.Err != nil {
		err = fmt.Errorf("%s: %w", ue.Op, ue.Err)
	}
	msg := err.Error()
	for _, m := range markers {
		if m != "" {
			msg = strings.ReplaceAll(msg, m, "[REDACTED]")
			msg = strings.ReplaceAll(msg, url.QueryEscape(m), "[REDACTED]")
		}
	}
	return errors.New(msg)
}

// RunCreator runs the fixed-backend mTLS Telemost SFU creator until ctx is canceled.
func RunCreator(ctx context.Context, cfg CreatorConfig, log *slog.Logger) error {
	if log == nil {
		log = slog.Default()
	}
	if ctx == nil {
		ctx = context.Background()
	}
	serverTLS, cookieStr, err := cfg.Validate()
	if err != nil {
		return redactCreatorError(err, cfg.RoomURI, cfg.CookieString)
	}
	if cfg.MaxLifetimeSeconds > 0 {
		var cancel context.CancelFunc
		ctx, cancel = context.WithTimeout(ctx, time.Duration(cfg.MaxLifetimeSeconds)*time.Second)
		defer cancel()
	}
	if cfg.GuestOnly {
		return runGuestCreator(ctx, cfg, serverTLS, log)
	}
	appVer := cfg.AppVersion
	if appVer == "" {
		appVer = defaultCreatorAppVersion
	}
	sdkVer := cfg.SDKVersion
	if sdkVer == "" {
		sdkVer = defaultCreatorSDKVersion
	}

	instanceID := uuid.New().String()
	api := tmapi.Client{Cookie: cookieStr, AppVersion: appVer, InstanceID: instanceID}
	roomURI := strings.TrimSpace(cfg.RoomURI)
	if roomURI == "" {
		if cfg.GuestOnly {
			return errors.New("guest_only mode requires explicit room_uri")
		}
		raw, status, err := api.DoWithContext(ctx, "POST", "/conferences?next_gen_media_platform_allowed=true", struct{}{})
		if err != nil {
			return fmt.Errorf("create conference failed: %w", redactCreatorError(err, cookieStr))
		}
		if status != 200 && status != 201 {
			return fmt.Errorf("create conference failed (status=%d)", status)
		}
		var conf struct {
			URI string `json:"uri"`
		}
		if err := json.Unmarshal(raw, &conf); err != nil || conf.URI == "" {
			return errors.New("empty conference uri from create")
		}
		roomURI = conf.URI
	}

	if cfg.RoomOutputPath != "" {
		if err := os.WriteFile(cfg.RoomOutputPath, []byte(roomURI+"\n"), 0o600); err != nil {
			return fmt.Errorf("write room output: %w", redactCreatorError(err, roomURI))
		}
	}

	connInfo, err := fetchCreatorConnection(ctx, api, roomURI)
	if err != nil {
		return redactCreatorError(err, roomURI, cookieStr)
	}
	log.Info("WebRTC session creator conference ready")

	runner := &creatorRunner{
		cfg:       cfg,
		api:       api,
		serverTLS: serverTLS,
		appVer:    appVer,
		sdkVer:    sdkVer,
		roomURI:   roomURI,
		connInfo:  connInfo,
		log:       log,
		peers:     make(map[string]string),
		seenPids:  make(map[string]bool),
	}
	return runner.run(ctx)
}

type joinerStatus struct {
	errCh   chan error
	errOnce sync.Once
}

func (s *joinerStatus) EmitStatus(_ string) {}
func (s *joinerStatus) EmitStatusError(msg string) {
	s.errOnce.Do(func() {
		s.errCh <- errors.New(msg)
	})
}

type pionConfigurer struct {
	ctx context.Context
	env *netenv.Env
}

func (p pionConfigurer) ConfigureSettingEngine(se *webrtc.SettingEngine) {
	se.SetNet(netenv.NewPionNet(p.ctx, p.env))
}

type guestJoiner interface {
	MarkConfigAcked()
	RunWithContext(ctx context.Context, jsonParams string)
	Close()
}

type guestJoinerFactory func(
	runCtx context.Context,
	env *netenv.Env,
	status *joinerStatus,
	logFn func(string, ...any),
	onConnected func(tunnel.DataTunnel),
) guestJoiner

func defaultGuestJoinerFactory(
	runCtx context.Context,
	env *netenv.Env,
	status *joinerStatus,
	logFn func(string, ...any),
	onConnected func(tunnel.DataTunnel),
) guestJoiner {
	resolveFn := func(host string) (string, error) {
		ips, err := env.ResolveHost(runCtx, host)
		if err != nil {
			return "", err
		}
		if len(ips) == 0 {
			return "", errors.New("empty dns address list")
		}
		return ips[0].String(), nil
	}
	j := joiner.NewTelemostHeadlessJoiner(
		logFn,
		resolveFn,
		status,
		pionConfigurer{ctx: runCtx, env: env},
		pion.AddTunnelTracks,
		pion.ReadTrack,
	)
	j.DialContext = env.DialContext
	j.OnConnected = onConnected
	return j
}

func runGuestCreator(ctx context.Context, cfg CreatorConfig, serverTLS *tls.Config, log *slog.Logger) error {
	return runGuestCreatorWithFactory(ctx, cfg, serverTLS, log, defaultGuestJoinerFactory)
}

func runGuestCreatorWithFactory(
	ctx context.Context,
	cfg CreatorConfig,
	serverTLS *tls.Config,
	log *slog.Logger,
	factory guestJoinerFactory,
) error {
	if log == nil {
		log = slog.Default()
	}
	if ctx == nil {
		ctx = context.Background()
	}
	if err := ctx.Err(); err != nil {
		return nil
	}

	roomURI := strings.TrimSpace(cfg.RoomURI)
	paramsJSON, err := json.Marshal(struct {
		JoinLink           string `json:"joinLink"`
		DisplayName        string `json:"displayName"`
		VP8FPS             int    `json:"vp8Fps"`
		VP8Batch           int    `json:"vp8Batch"`
		Reliable           bool   `json:"reliable"`
		DualTrack          bool   `json:"dualTrack"`
		PublishSilentAudio bool   `json:"publishSilentAudio,omitempty"`
	}{
		JoinLink:           roomURI,
		DisplayName:        "FractureCreator",
		VP8FPS:             webrtcsignaling.VideoFPS,
		VP8Batch:           webrtcsignaling.VideoBatch,
		Reliable:           true,
		DualTrack:          false,
		PublishSilentAudio: cfg.PublishSilentAudio,
	})
	if err != nil {
		return errors.New("failed to encode guest creator params")
	}

	runCtx, cancel := context.WithCancel(ctx)
	defer cancel()

	var stopping atomic.Bool
	var mu sync.Mutex
	var stopped bool
	var handler *webrtcsignaling.CreatorStreamHandler

	safeLog := func(format string, _ ...any) {
		if stopping.Load() {
			return
		}
		switch format {
		case "telemost-joiner: ws connected":
			log.Info("WebRTC guest session creator signaling connected", "phase", "connecting")
		case "telemost-joiner: === VP8 TUNNEL CONNECTED ===":
			log.Info("WebRTC guest session creator media tunnel connected", "phase", "tunnel_attached")
		case "telemost-joiner: sub remote track: %s":
			log.Info("WebRTC guest session creator subscriber track active")
		case "telemost-joiner: silent audio track publishing":
			log.Info("WebRTC guest session creator silent audio track publishing")
		}
	}

	onConnected := func(tun tunnel.DataTunnel) {
		if stopping.Load() || tun == nil {
			return
		}
		var handlerConfigAcked atomic.Bool
		var handlerBackendConnected atomic.Bool
		mu.Lock()
		if stopped || runCtx.Err() != nil {
			mu.Unlock()
			return
		}
		prev := handler
		handler = webrtcsignaling.NewCreatorStreamHandlerWithCallbacks(
			tun,
			serverTLS,
			cfg.BackendAddr,
			func(_, _, _ int) {
				if stopping.Load() || !handlerConfigAcked.CompareAndSwap(false, true) {
					return
				}
				// Allowed pre-mTLS readiness stage only; never dial backend before client mTLS.
				log.Info("WebRTC guest session creator config acked", "phase", "config_ack")
			},
			func() {
				if stopping.Load() || !handlerBackendConnected.CompareAndSwap(false, true) {
					return
				}
				log.Info("WebRTC guest session creator backend connected", "phase", "backend_connected")
			},
		)
		mu.Unlock()
		log.Info("WebRTC guest session creator handler attached", "phase", "negotiated")
		if prev != nil {
			prev.Close()
		}
	}

	status := &joinerStatus{errCh: make(chan error, 1)}
	env := &netenv.Env{}
	guest := factory(runCtx, env, status, safeLog, onConnected)
	if guest == nil {
		return errors.New("guest creator initialization returned nil")
	}
	// Mark config acked before starting so the creator side never emits joiner MsgConfig frames.
	guest.MarkConfigAcked()

	log.Info("WebRTC guest session creator starting")
	runDone := make(chan struct{})
	go func() {
		defer close(runDone)
		guest.RunWithContext(runCtx, string(paramsJSON))
	}()

	select {
	case <-runCtx.Done():
	case <-runDone:
	}

	mu.Lock()
	stopped = true
	stopping.Store(true)
	h := handler
	handler = nil
	mu.Unlock()

	cancel()
	guest.Close()
	<-runDone

	mu.Lock()
	late := handler
	handler = nil
	mu.Unlock()

	if h != nil {
		h.Close()
	}
	if late != nil {
		late.Close()
	}
	log.Info("WebRTC guest session creator stopped")

	if ctx.Err() != nil {
		return nil
	}
	select {
	case runErr := <-status.errCh:
		if runErr != nil {
			return redactCreatorError(runErr, cfg.RoomURI, cfg.CookieString)
		}
	default:
	}
	return errors.New("WebRTC guest session creator exited")
}

type creatorConnInfo struct {
	roomID         string
	peerID         string
	credentials    string
	mediaServerURL string
	serviceName    string
	iceServers     []webrtc.ICEServer
	stateIntervalS int
}

func fetchCreatorConnection(ctx context.Context, api tmapi.Client, roomURI string) (*creatorConnInfo, error) {
	confURL := url.QueryEscape(roomURI)
	connPath := "/conferences/" + confURL + "/connection?next_gen_media_platform_allowed=true&display_name=FractureCreator&waiting_room_supported=true"
	raw, status, err := api.DoWithContext(ctx, "GET", connPath, nil)
	if err != nil {
		return nil, redactCreatorError(err, roomURI, api.Cookie)
	}
	if status != 200 {
		return nil, fmt.Errorf("get connection status %d", status)
	}

	var initial struct {
		ConnectionType string `json:"connection_type"`
		ClientConfig   struct {
			CheckInterval int `json:"conference_check_access_interval_ms"`
		} `json:"client_configuration"`
	}
	_ = json.Unmarshal(raw, &initial)
	if initial.ConnectionType == "WAITING_ROOM" {
		interval := initial.ClientConfig.CheckInterval
		if interval <= 0 {
			interval = 3000
		}
		checkPath := "/conferences/" + confURL + "/waiting-rooms/check-access"
		for {
			select {
			case <-ctx.Done():
				return nil, ctx.Err()
			case <-time.After(time.Duration(interval) * time.Millisecond):
			}
			checkBody, checkStatus, checkErr := api.DoWithContext(ctx, "GET", checkPath, nil)
			if checkErr != nil {
				return nil, redactCreatorError(checkErr, roomURI, api.Cookie)
			}
			if checkStatus != 200 {
				return nil, fmt.Errorf("waiting room check-access status %d", checkStatus)
			}
			var check struct {
				Admitted bool `json:"admitted"`
			}
			_ = json.Unmarshal(checkBody, &check)
			if check.Admitted {
				break
			}
		}
		raw, status, err = api.DoWithContext(ctx, "GET", connPath, nil)
		if err != nil {
			return nil, redactCreatorError(err, roomURI, api.Cookie)
		}
		if status != 200 {
			return nil, fmt.Errorf("post-admit connection status %d", status)
		}
	}
	var resp struct {
		PeerID       string `json:"peer_id"`
		RoomID       string `json:"room_id"`
		Credentials  string `json:"credentials"`
		ClientConfig struct {
			MediaServerURL string `json:"media_server_url"`
			ServiceName    string `json:"service_name"`
			ICEServers     []struct {
				URLs       []string `json:"urls"`
				Username   string   `json:"username"`
				Credential string   `json:"credential"`
			} `json:"ice_servers"`
			StateInterval int `json:"state_check_interval_seconds"`
		} `json:"client_configuration"`
	}
	if err := json.Unmarshal(raw, &resp); err != nil || resp.ClientConfig.MediaServerURL == "" {
		return nil, errors.New("invalid WebRTC connection payload")
	}
	ice := make([]webrtc.ICEServer, 0, len(resp.ClientConfig.ICEServers))
	for _, s := range resp.ClientConfig.ICEServers {
		entry := webrtc.ICEServer{URLs: s.URLs}
		if s.Username != "" {
			entry.Username = s.Username
			entry.Credential = s.Credential
		}
		ice = append(ice, entry)
	}
	return &creatorConnInfo{
		roomID:         resp.RoomID,
		peerID:         resp.PeerID,
		credentials:    resp.Credentials,
		mediaServerURL: resp.ClientConfig.MediaServerURL,
		serviceName:    resp.ClientConfig.ServiceName,
		iceServers:     ice,
		stateIntervalS: resp.ClientConfig.StateInterval,
	}, nil
}

type creatorRunner struct {
	cfg       CreatorConfig
	api       tmapi.Client
	serverTLS *tls.Config
	appVer    string
	sdkVer    string
	roomURI   string
	connInfo  *creatorConnInfo
	log       *slog.Logger

	mu          sync.Mutex
	ws          *websocket.Conn
	pubPC       *webrtc.PeerConnection
	subPC       *webrtc.PeerConnection
	tun         *rtc.VP8DataTunnel
	mt          *rtc.MultiTrackTunnel
	handler     *webrtcsignaling.CreatorStreamHandler
	obf         *tunnel.TunnelObfuscator
	pubSeq      int
	subSeq      int
	pubSet      bool
	subSet      bool
	pubPend     []webrtc.ICECandidateInit
	subPend     []webrtc.ICECandidateInit
	setSlotsKey int
	peers       map[string]string
	seenPids    map[string]bool
	fired       bool
}

func (r *creatorRunner) run(ctx context.Context) error {
	obf, err := tunnel.NewTunnelObfuscator(tunnel.DeriveSecretFromJoinLink(r.roomURI))
	if err != nil {
		return err
	}
	r.obf = obf

	wsHeader := headless.ChromeWindows.Headers(headless.DestWebSocket)
	wsHeader.Set("Origin", tmapi.Origin)
	dialer := headless.ChromeWindows.WebSocketDialer(headless.TLSOptions{})

	for {
		if ctx.Err() != nil {
			return nil
		}
		ws, _, err := dialer.DialContext(ctx, r.connInfo.mediaServerURL, wsHeader)
		if err != nil {
			select {
			case <-ctx.Done():
				return nil
			case <-time.After(5 * time.Second):
				continue
			}
		}
		r.mu.Lock()
		r.ws = ws
		r.mu.Unlock()

		r.sendHello()

		sessionDone := make(chan struct{})
		go func() {
			select {
			case <-ctx.Done():
				_ = ws.Close()
			case <-sessionDone:
			}
		}()

		go r.pingLoop(ctx, sessionDone)
		go r.requestStatesLoop(ctx, sessionDone)
		if !r.cfg.GuestOnly {
			go r.admitLoop(ctx, sessionDone)
		}

		for {
			_, raw, readErr := ws.ReadMessage()
			if readErr != nil {
				break
			}
			r.handleWSMessage(raw)
		}
		close(sessionDone)
		r.closeMedia()

		if ctx.Err() != nil {
			return nil
		}
		select {
		case <-ctx.Done():
			return nil
		case <-time.After(3 * time.Second):
		}
		if nextConn, err := fetchCreatorConnection(ctx, r.api, r.roomURI); err == nil {
			r.connInfo = nextConn
		}
	}
}

func (r *creatorRunner) wsSend(msg any) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.ws != nil {
		_ = r.ws.WriteJSON(msg)
	}
}

func (r *creatorRunner) ack(uid string) {
	if uid == "" {
		return
	}
	r.wsSend(map[string]any{
		"uid": uid,
		"ack": map[string]any{"status": map[string]any{"code": "OK", "description": ""}},
	})
}

func (r *creatorRunner) sendHello() {
	r.wsSend(map[string]any{
		"uid": uuid.New().String(),
		"hello": map[string]any{
			"participantMeta":       map[string]any{"name": "FractureCreator", "role": "SPEAKER", "description": "", "sendAudio": false, "sendVideo": true},
			"participantAttributes": map[string]any{"name": "FractureCreator", "role": "SPEAKER", "description": ""},
			"sendAudio":             false, "sendVideo": true, "sendSharing": false,
			"participantId": r.connInfo.peerID, "roomId": r.connInfo.roomID,
			"serviceName": r.connInfo.serviceName, "credentials": r.connInfo.credentials,
			"capabilitiesOffer":   tmapi.CapabilitiesOffer,
			"sdkInfo":             map[string]any{"implementation": "browser", "version": r.sdkVer, "userAgent": headless.ChromeWindows.UserAgent(), "hwConcurrency": 4},
			"sdkInitializationId": uuid.New().String(),
			"disablePublisher":    false, "disableSubscriber": false, "disableSubscriberAudio": false,
		},
	})
}

func (r *creatorRunner) pingLoop(ctx context.Context, done <-chan struct{}) {
	t := time.NewTicker(5 * time.Second)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-done:
			return
		case <-t.C:
			r.wsSend(map[string]any{"uid": uuid.New().String(), "ping": map[string]any{}})
		}
	}
}

func (r *creatorRunner) requestStatesLoop(ctx context.Context, done <-chan struct{}) {
	interval := r.connInfo.stateIntervalS
	if interval <= 0 {
		interval = 30
	}
	_ = r.api.RequestStatesContext(ctx, r.roomURI, r.connInfo.peerID)
	t := time.NewTicker(time.Duration(interval) * time.Second)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-done:
			return
		case <-t.C:
			_ = r.api.RequestStatesContext(ctx, r.roomURI, r.connInfo.peerID)
		}
	}
}

func (r *creatorRunner) admitLoop(ctx context.Context, done <-chan struct{}) {
	r.pollAndAdmit()
	t := time.NewTicker(5 * time.Second)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-done:
			return
		case <-t.C:
			r.pollAndAdmit()
		}
	}
}

func (r *creatorRunner) isAllowedDisplayName(name string) bool {
	if len(r.cfg.AllowedDisplayNames) == 0 {
		return true
	}
	for _, allowed := range r.cfg.AllowedDisplayNames {
		if strings.TrimSpace(allowed) != "" && name == allowed {
			return true
		}
	}
	return false
}

func (r *creatorRunner) pollAndAdmit() {
	confURL := url.QueryEscape(r.roomURI)
	raw, status, err := r.api.Do("GET", "/conferences/"+confURL+"/waiting-rooms/peers", nil)
	if err != nil || status != 200 {
		return
	}
	var resp struct {
		Peers []struct {
			PeerID      string `json:"peer_id"`
			DisplayName string `json:"display_name"`
		} `json:"peers"`
	}
	if err := json.Unmarshal(raw, &resp); err != nil || len(resp.Peers) == 0 {
		return
	}
	for _, p := range resp.Peers {
		if p.PeerID == "" || !r.isAllowedDisplayName(p.DisplayName) {
			continue
		}
		_, _, _ = r.api.Do("PUT", "/conferences/"+confURL+"/commands/admit?peer_id="+url.QueryEscape(p.PeerID), nil)
		return
	}
}

func (r *creatorRunner) sendStartupSlotsRamp() {
	for i := 0; i < 4; i++ {
		r.setSlotsKey++
		r.wsSend(tmapi.StartupSetSlotsMessage(i, r.setSlotsKey))
	}
}

func (r *creatorRunner) parseICEServersFromHello(sh map[string]any) {
	rtcCfg, ok := sh["rtcConfiguration"].(map[string]any)
	if !ok {
		return
	}
	servers, ok := rtcCfg["iceServers"].([]any)
	if !ok {
		return
	}
	parsed := make([]webrtc.ICEServer, 0, len(servers))
	for _, item := range servers {
		sm, _ := item.(map[string]any)
		var urls []string
		if rawURLs, ok := sm["urls"].([]any); ok {
			for _, u := range rawURLs {
				if us, ok := u.(string); ok {
					urls = append(urls, us)
				}
			}
		}
		ice := webrtc.ICEServer{URLs: urls}
		if u, ok := sm["username"].(string); ok && u != "" {
			ice.Username = u
			ice.Credential, _ = sm["credential"].(string)
		}
		parsed = append(parsed, ice)
	}
	if len(parsed) > 0 {
		r.connInfo.iceServers = parsed
	}
}

func (r *creatorRunner) applyDescriptionSnapshot(descs []any) {
	r.mu.Lock()
	r.peers = make(map[string]string)
	r.mu.Unlock()
	for _, d := range descs {
		if dm, ok := d.(map[string]any); ok {
			r.applyDescriptionEntry(dm)
		}
	}
}

func (r *creatorRunner) applyDescriptionEntry(dm map[string]any) {
	pid, _ := dm["id"].(string)
	if pid == "" || pid == r.connInfo.peerID {
		return
	}
	name := ""
	if meta, ok := dm["meta"].(map[string]any); ok {
		name, _ = meta["name"].(string)
	}
	_, disconnected := dm["disconnectedAt"]
	r.mu.Lock()
	if r.peers == nil {
		r.peers = make(map[string]string)
	}
	if r.seenPids == nil {
		r.seenPids = make(map[string]bool)
	}
	_, wasKnown := r.peers[pid]
	newArrival := false
	if disconnected {
		delete(r.peers, pid)
	} else {
		r.peers[pid] = name
		if !r.seenPids[pid] {
			r.seenPids[pid] = true
			newArrival = true
		}
	}
	r.mu.Unlock()

	if disconnected {
		if !wasKnown && r.cfg.EnforceSinglePeer && !r.cfg.GuestOnly {
			go r.kickPeer(pid)
		}
		return
	}
	if newArrival && r.cfg.EnforceSinglePeer && !r.cfg.GuestOnly {
		r.keepOnly(pid)
	}
}

func (r *creatorRunner) handleRemoveDescription(rd map[string]any) {
	ids, _ := rd["descriptionId"].([]any)
	for _, id := range ids {
		pid, _ := id.(string)
		if pid == "" {
			continue
		}
		r.mu.Lock()
		delete(r.peers, pid)
		r.mu.Unlock()
	}
}

func (r *creatorRunner) keepOnly(keepPid string) {
	r.mu.Lock()
	victims := make([]string, 0, len(r.peers))
	for pid := range r.peers {
		if pid != keepPid {
			victims = append(victims, pid)
			delete(r.peers, pid)
		}
	}
	r.mu.Unlock()
	for _, pid := range victims {
		go r.kickPeer(pid)
	}
}

func (r *creatorRunner) kickPeer(peerID string) {
	if peerID == "" {
		return
	}
	confURL := url.QueryEscape(r.roomURI)
	_, _, _ = r.api.Do("POST", "/conferences/"+confURL+"/commands/kick?peer_id="+url.QueryEscape(peerID)+"&with_ban=false", nil)
}

func (r *creatorRunner) initMedia() {
	r.closeMedia()
	r.pubSeq = 1
	r.subSeq = 0
	r.pubSet = false
	r.subSet = false
	r.fired = false

	cfg := webrtc.Configuration{ICEServers: r.connInfo.iceServers}
	pubPC, err := tmapi.NewPeerConnection(cfg)
	if err != nil {
		return
	}
	subPC, err := tmapi.NewPeerConnection(cfg)
	if err != nil {
		_ = pubPC.Close()
		return
	}
	r.pubPC = pubPC
	r.subPC = subPC

	sampleTrack, _ := webrtc.NewTrackLocalStaticSample(webrtc.RTPCodecCapability{MimeType: webrtc.MimeTypeVP8})
	audioTrack, _ := webrtc.NewTrackLocalStaticRTP(webrtc.RTPCodecCapability{MimeType: webrtc.MimeTypeOpus})
	_, _ = pubPC.AddTransceiverFromTrack(audioTrack, webrtc.RTPTransceiverInit{Direction: webrtc.RTPTransceiverDirectionSendonly})
	if vtr, _ := pubPC.AddTransceiverFromTrack(sampleTrack, webrtc.RTPTransceiverInit{Direction: webrtc.RTPTransceiverDirectionSendonly}); vtr != nil {
		go rtc.DrainSenderRTCP(vtr.Sender())
	}

	pubPC.OnICECandidate(func(c *webrtc.ICECandidate) {
		if c != nil {
			r.sendICE(c, "PUBLISHER", r.pubSeq)
		}
	})
	subPC.OnICECandidate(func(c *webrtc.ICECandidate) {
		if c != nil {
			r.sendICE(c, "SUBSCRIBER", r.subSeq)
		}
	})
	pubPC.OnConnectionStateChange(func(state webrtc.PeerConnectionState) {
		if state == webrtc.PeerConnectionStateConnected {
			r.mu.Lock()
			if r.tun == nil {
				r.tun = rtc.NewVP8DataTunnel(sampleTrack, r.obf, func(string, ...any) {})
				r.tun.Start(0, 0)
				r.mt = rtc.NewMultiTrackTunnel([]*rtc.VP8DataTunnel{r.tun})
				r.mt.SetOnData(func(payload []byte) { r.activateTunnel(payload) })
			}
			r.mu.Unlock()
		}
	})
	subPC.OnTrack(func(track *webrtc.TrackRemote, _ *webrtc.RTPReceiver) {
		go r.readTrack(track)
	})
}

func (r *creatorRunner) activateTunnel(payload []byte) {
	r.mu.Lock()
	if r.fired {
		r.mu.Unlock()
		return
	}
	r.fired = true
	mt := r.mt
	r.mu.Unlock()

	var tun tunnel.DataTunnel = mt
	useKCP := false
	if !tunnel.LooksLikeRelayFrame(payload) {
		tun = rtc.NewMultiTrackKCPTunnel(mt, func(string, ...any) {})
		useKCP = true
	}
	handler := webrtcsignaling.NewCreatorStreamHandler(tun, r.serverTLS, r.cfg.BackendAddr, nil)
	r.mu.Lock()
	r.handler = handler
	r.mu.Unlock()
	if useKCP {
		if kt, ok := tun.(*rtc.MultiTrackKCPTunnel); ok {
			kt.InjectSegment(payload)
		}
	} else {
		mt.DeliverData(payload)
	}
}

func (r *creatorRunner) readTrack(track *webrtc.TrackRemote) {
	if track.Codec().MimeType != webrtc.MimeTypeVP8 {
		buf := make([]byte, common.UDPBufSize)
		for {
			if _, _, err := track.Read(buf); err != nil {
				return
			}
		}
	}
	var vp8Pkt codecs.VP8Packet
	var frameBuf []byte
	var lastSeq uint16
	haveLast := false
	valid := false
	buf := make([]byte, common.RTPBufSize)
	for {
		n, _, err := track.Read(buf)
		if err != nil {
			return
		}
		pkt := &rtp.Packet{}
		if pkt.Unmarshal(buf[:n]) != nil {
			continue
		}
		if haveLast && pkt.SequenceNumber != lastSeq+1 {
			valid = false
			frameBuf = frameBuf[:0]
		}
		lastSeq = pkt.SequenceNumber
		haveLast = true
		vp8Payload, err := vp8Pkt.Unmarshal(pkt.Payload)
		if err != nil {
			valid = false
			frameBuf = frameBuf[:0]
			continue
		}
		if vp8Pkt.S == 1 {
			frameBuf = frameBuf[:0]
			valid = true
		}
		if !valid {
			continue
		}
		frameBuf = append(frameBuf, vp8Payload...)
		if !pkt.Marker {
			continue
		}
		res := r.obf.Decode(frameBuf)
		frameBuf = frameBuf[:0]
		valid = false
		if !res.HasFrame || res.SelfEcho {
			continue
		}
		if res.PeerRestart {
			r.mu.Lock()
			r.fired = false
			if r.handler != nil {
				r.handler.Reset()
			}
			if r.mt != nil {
				r.mt.SetOnData(func(payload []byte) { r.activateTunnel(payload) })
			}
			r.mu.Unlock()
		}
		if res.Keepalive || len(res.Payload) == 0 {
			continue
		}
		if r.tun != nil && r.tun.OnData != nil {
			r.tun.OnData(res.Payload)
		}
	}
}

func (r *creatorRunner) sendICE(c *webrtc.ICECandidate, target string, pcSeq int) {
	cj := c.ToJSON()
	mid := ""
	if cj.SDPMid != nil {
		mid = *cj.SDPMid
	}
	var idx uint16
	if cj.SDPMLineIndex != nil {
		idx = *cj.SDPMLineIndex
	}
	r.wsSend(map[string]any{
		"uid": uuid.New().String(),
		"webrtcIceCandidate": map[string]any{
			"candidate": cj.Candidate, "sdpMid": mid,
			"sdpMlineIndex": idx, "target": target, "pcSeq": pcSeq,
		},
	})
}

func (r *creatorRunner) handleWSMessage(raw []byte) {
	var msg map[string]any
	if err := json.Unmarshal(raw, &msg); err != nil {
		return
	}
	uid, _ := msg["uid"].(string)
	switch {
	case msg["serverHello"] != nil:
		if shMap, ok := msg["serverHello"].(map[string]any); ok {
			r.parseICEServersFromHello(shMap)
		}
		r.ack(uid)
		r.sendStartupSlotsRamp()
		r.wsSend(tmapi.SetSlotsOffsetMessage(0))
		r.initMedia()
	case msg["subscriberSdpOffer"] != nil:
		so, _ := msg["subscriberSdpOffer"].(map[string]any)
		sdp, _ := so["sdp"].(string)
		pcSeq, _ := so["pcSeq"].(float64)
		r.subSeq = int(pcSeq)
		r.ack(uid)
		if err := r.subPC.SetRemoteDescription(webrtc.SessionDescription{Type: webrtc.SDPTypeOffer, SDP: sdp}); err == nil {
			r.subSet = true
			for _, c := range r.subPend {
				_ = r.subPC.AddICECandidate(c)
			}
			r.subPend = nil
			if ans, err := r.subPC.CreateAnswer(nil); err == nil {
				_ = r.subPC.SetLocalDescription(ans)
				r.wsSend(map[string]any{
					"uid":                 uuid.New().String(),
					"subscriberSdpAnswer": map[string]any{"sdp": ans.SDP, "pcSeq": r.subSeq},
				})
				if offer, err := r.pubPC.CreateOffer(nil); err == nil {
					_ = r.pubPC.SetLocalDescription(offer)
					offer.SDP = tmapi.MungeSDPAddVideoContent(offer.SDP)
					r.wsSend(map[string]any{
						"uid":               uuid.New().String(),
						"publisherSdpOffer": map[string]any{"pcSeq": r.pubSeq, "sdp": offer.SDP, "tracks": []any{}},
					})
				}
			}
		}
	case msg["publisherSdpAnswer"] != nil:
		pa, _ := msg["publisherSdpAnswer"].(map[string]any)
		sdp, _ := pa["sdp"].(string)
		if err := r.pubPC.SetRemoteDescription(webrtc.SessionDescription{Type: webrtc.SDPTypeAnswer, SDP: sdp}); err == nil {
			r.pubSet = true
			for _, c := range r.pubPend {
				_ = r.pubPC.AddICECandidate(c)
			}
			r.pubPend = nil
			r.wsSend(tmapi.SdkCodecsInfoMessage())
			r.wsSend(tmapi.UpdatePublisherTrackDescriptionMessage(r.pubPC, "Microphone", "Camera"))
		}
	case msg["webrtcIceCandidate"] != nil:
		ic, _ := msg["webrtcIceCandidate"].(map[string]any)
		cand, _ := ic["candidate"].(string)
		mid, _ := ic["sdpMid"].(string)
		target, _ := ic["target"].(string)
		sdpIdx, _ := ic["sdpMlineIndex"].(float64)
		idx := uint16(sdpIdx)
		ci := webrtc.ICECandidateInit{Candidate: cand, SDPMid: &mid, SDPMLineIndex: &idx}
		if target == "PUBLISHER" {
			if r.pubSet {
				_ = r.pubPC.AddICECandidate(ci)
			} else {
				r.pubPend = append(r.pubPend, ci)
			}
		} else {
			if r.subSet {
				_ = r.subPC.AddICECandidate(ci)
			} else {
				r.subPend = append(r.subPend, ci)
			}
		}
		r.ack(uid)
	case msg["ack"] != nil:
		// Server acknowledgement; nothing to ack back.
	case msg["updateDescription"] != nil:
		udMap, _ := msg["updateDescription"].(map[string]any)
		descs, _ := udMap["description"].([]any)
		r.applyDescriptionSnapshot(descs)
		r.ack(uid)
	case msg["upsertDescription"] != nil:
		udMap, _ := msg["upsertDescription"].(map[string]any)
		descs, _ := udMap["description"].([]any)
		for _, d := range descs {
			if dm, ok := d.(map[string]any); ok {
				r.applyDescriptionEntry(dm)
			}
		}
		r.ack(uid)
	case msg["removeDescription"] != nil:
		rdMap, _ := msg["removeDescription"].(map[string]any)
		r.handleRemoveDescription(rdMap)
		r.ack(uid)
	case msg["notification"] != nil, msg["participantsChanged"] != nil:
		r.ack(uid)
		if !r.cfg.GuestOnly {
			go r.pollAndAdmit()
		}
	default:
		if uid != "" {
			r.ack(uid)
		}
	}
}

func (r *creatorRunner) closeMedia() {
	r.mu.Lock()
	tun := r.tun
	pub := r.pubPC
	sub := r.subPC
	h := r.handler
	r.tun = nil
	r.pubPC = nil
	r.subPC = nil
	r.handler = nil
	r.mt = nil
	r.mu.Unlock()

	if h != nil {
		h.Reset()
	}
	if tun != nil {
		tun.Stop()
	}
	if pub != nil {
		_ = pub.Close()
	}
	if sub != nil {
		_ = sub.Close()
	}
}

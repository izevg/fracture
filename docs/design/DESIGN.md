---
name: Neo-Vortex
colors:
  surface: '#131315'
  surface-dim: '#131315'
  surface-bright: '#39393b'
  surface-container-lowest: '#0e0e10'
  surface-container-low: '#1c1b1d'
  surface-container: '#201f21'
  surface-container-high: '#2a2a2c'
  surface-container-highest: '#353437'
  on-surface: '#e5e1e4'
  on-surface-variant: '#c2caad'
  inverse-surface: '#e5e1e4'
  inverse-on-surface: '#313032'
  outline: '#8c9479'
  outline-variant: '#434933'
  surface-tint: '#a0d800'
  primary: '#ffffff'
  on-primary: '#253600'
  primary-container: '#b7f700'
  on-primary-container: '#506e00'
  inverse-primary: '#4b6700'
  secondary: '#c0c1ff'
  on-secondary: '#1000a9'
  secondary-container: '#3131c0'
  on-secondary-container: '#b0b2ff'
  tertiary: '#ffffff'
  on-tertiary: '#00363a'
  tertiary-container: '#7df4ff'
  on-tertiary-container: '#006f77'
  error: '#ffb4ab'
  on-error: '#690005'
  error-container: '#93000a'
  on-error-container: '#ffdad6'
  primary-fixed: '#b7f700'
  primary-fixed-dim: '#a0d800'
  on-primary-fixed: '#141f00'
  on-primary-fixed-variant: '#374e00'
  secondary-fixed: '#e1e0ff'
  secondary-fixed-dim: '#c0c1ff'
  on-secondary-fixed: '#07006c'
  on-secondary-fixed-variant: '#2f2ebe'
  tertiary-fixed: '#7df4ff'
  tertiary-fixed-dim: '#00dbe9'
  on-tertiary-fixed: '#002022'
  on-tertiary-fixed-variant: '#004f54'
  background: '#131315'
  on-background: '#e5e1e4'
  surface-variant: '#353437'
typography:
  display:
    fontFamily: Space Grotesk
    fontSize: 48px
    fontWeight: '700'
    lineHeight: '1.1'
    letterSpacing: -0.02em
  headline-lg:
    fontFamily: Space Grotesk
    fontSize: 32px
    fontWeight: '600'
    lineHeight: '1.2'
  headline-lg-mobile:
    fontFamily: Space Grotesk
    fontSize: 24px
    fontWeight: '600'
    lineHeight: '1.2'
  body-md:
    fontFamily: Geist
    fontSize: 16px
    fontWeight: '400'
    lineHeight: '1.6'
  code-sm:
    fontFamily: JetBrains Mono
    fontSize: 13px
    fontWeight: '500'
    lineHeight: '1.4'
  label-caps:
    fontFamily: JetBrains Mono
    fontSize: 11px
    fontWeight: '700'
    lineHeight: '1'
    letterSpacing: 0.1em
rounded:
  sm: 0.125rem
  DEFAULT: 0.25rem
  md: 0.375rem
  lg: 0.5rem
  xl: 0.75rem
  full: 9999px
spacing:
  unit: 4px
  container-padding: 24px
  stack-gap: 16px
  grid-gutter: 20px
---

## Brand & Style
The design system is built on a **Neo-Cyberpunk** aesthetic, tailored for a high-performance VLESS/XRay VPN client. The brand personality is aggressive, precise, and unapologetically technical. It targets "power users" who value privacy as a high-tech tool rather than a corporate checkbox.

The UI utilizes **Glassmorphism 2.0**, moving away from simple frost to complex layered translucency. Visuals should evoke a "digital cockpit" feel—dark, immersive, and high-contrast. Surface treatments use deep charcoal bases with vibrant neon accents to create a sense of focused energy and unbreakable encryption.

## Colors
The palette is rooted in a "Deep Space" neutral base to ensure maximum pop for functional accents.
- **Primary (Acid Green):** Used exclusively for "Active," "Connected," and "Secure" states. It represents the "Go" signal in a high-tech environment.
- **Secondary (Electric Indigo):** Used for primary actions and brand flourishes. It provides a sophisticated contrast to the primary green.
- **Tertiary (Cyber Cyan):** Reserved for data visualization, latency indicators (ping), and technical readouts.
- **Surface Strategy:** Backgrounds are not pure black but a layered `#0A0A0C` to allow for subtle depth and glow effects.

## Typography
This design system employs a three-tier typographic hierarchy:
- **Display/Headlines:** Space Grotesk provides a geometric, futuristic feel with tight tracking for a "hype" look.
- **Body:** Geist offers a clean, technical Swiss-style readability that feels at home in developer-adjacent tools.
- **Data/Labels:** JetBrains Mono is used for all technical metadata (IP addresses, port numbers, encryption protocols) to reinforce the "XRay" technical nature of the client.

All labels should be uppercase with wide tracking to evoke a "HUD" (Heads-Up Display) aesthetic.

## Layout & Spacing
The layout follows a **Fluid HUD** model. Components are treated as modular "panels" within a dashboard. 

- **Grid:** A 12-column grid on desktop, 4-column on mobile.
- **Rhythm:** A strict 4px baseline grid ensures technical precision. 
- **Adaptation:** Mobile portrait (<600px) uses a labeled bottom bar; landscape and ≥600px use a left navigation rail (72–80px, Control Wing). The connection toggle lives on the Connection screen — compact (`sm`) in rail mode so the toggle and a key metric stay in the first viewport at 360px height. On desktop, connection status occupies the persistent sidebar / Control Wing.

## Elevation & Depth
Depth is created through **Luminance and Refraction** rather than traditional shadows.
- **Glass Surfaces:** Containers use a background blur (`backdrop-filter: blur(20px)`) with a semi-transparent fill (`rgba(255, 255, 255, 0.03)`).
- **Glowing Borders:** Instead of shadows, use 1px solid borders with a linear gradient (top-left to bottom-right). For active states, these borders should have a subtle outer glow (`box-shadow: 0 0 15px rgba(primary, 0.3)`).
- **Z-Axis:** Higher elevation levels are indicated by increased opacity of the glass fill and brighter border gradients.

## Shapes
The shape language is "Soft-Industrial." While the aesthetic is futuristic, the corners are slightly softened to maintain a premium feel. 
- **Standard Radius:** 4px to 8px. 
- **Interactions:** Buttons should use the `Soft` setting (0.25rem) but can transition to a more pronounced "squircle" for main action buttons to draw the eye. 
- **Clipping:** Use hard edges for decorative "inner-frame" elements to maintain a technical, engineered look.

## Components
- **Connection Toggle:** A large, central interactive element. Use a "Power-on" physical metaphor with an Acid Green glow when active.
- **Status Chips:** Small, monospaced labels (e.g., `VLESS`, `TLS`) with high-contrast background fills.
- **Data Visualizers:** Use thin-stroke line charts for latency and bandwidth. Use Cyan for download and Indigo for upload.
- **Input Fields:** Dark, recessed backgrounds with "Neon Focus" states—when focused, the border glows in the Primary color.
- **Server Cards:** Glass panels with a vertical "Signal Strength" bar on the left edge.
- **Terminal View:** A collapsible component for real-time XRay logs, using JetBrains Mono and low-opacity Acid Green text.
## Motion inventory

Scope: motion audit from the Neo-Vortex design references; production layer is `src/index.css` + `tailwind.config.js`, used by `src/design-system/neo/*` and `src/features/telemetry/view/*`.

Wave 1 (Milestone 2.1) — полный аудит motion из 10 HTML design references.
Целевой production layer: `src/index.css` + `tailwind.config.js` → семантическое использование в `design-system/neo/*`.

**Reduced-motion policy (global):** все бесконечные анимации останавливаются при `prefers-reduced-motion: reduce`; критические состояния сохраняются через цвет, текст и иконки.

---

### Shared Motion Primitives (cross-screen)

| Selector / Pattern | Trigger | Keyframes | Duration | Easing | Repeat | Reduced Motion | Production Utility | Neo* Target |
|---|---|---|---|---|---|---|---|---|
| Bottom nav item (inactive) | hover | color transition | 300ms | ease-out | once | instant color | `neo-nav-pop` | `NeoBottomNav` |
| Bottom nav item | active (tap) | scale 0.9 | 300ms | ease-out | once | no scale | `neo-nav-pop` | `NeoBottomNav` |
| Bottom nav item (active pill) | — | static glow shadow | — | — | — | preserved glow | `neo-nav-pop` + active styles | `NeoBottomNav` |
| Header icon button | hover | color | 200ms | ease-out | once | instant | `neo-interactive-press` | `NeoScreenFrame` |
| Header icon button | active | scale 0.95 | 200ms | ease-out | once | no scale | `neo-interactive-press` | `NeoScreenFrame` |
| FAB (mobile add) | active | scale 0.9 | transform default | ease-out | once | no scale | `neo-fab-press` | `NeoButton` |
| Live status dot (`w-2 h-2 animate-pulse`) | connected/live | opacity + glow pulse | 2s | ease-in-out | infinite | static glow dot | `neo-status-pulse` | `NeoBadge`, `NeoSidebar` |
| Switch thumb | checked toggle | translate-x + bg | `after:transition-all` | default | once | instant | `NeoSwitch` (internal) | `NeoSwitch` |
| Card group hover overlay | group-hover | opacity 0→1 | 300ms | ease-out | once | static overlay at 0 | `neo-card-hover` | `NeoPanel` |
| Card title on hover | group-hover | color → primary-fixed | 300ms | ease-out | once | instant color | `neo-card-hover` | `NeoPanel` |
| Search / input frame | focus-within | border + icon color | 300ms | ease-out | once | static neon border | `neo-focus-neon` | `NeoInputFrame` |
| Terminal cursor `_` | live stream | opacity blink | 1s | step-end | infinite | solid cursor | `neo-terminal-cursor` | `NeoTerminal` |
| Terminal new log line | append | fade + slide up | 300ms | ease-out | once | instant opacity 1 | `neo-log-line-enter` | `NeoTerminal` |
| Topology route line | connected flow | stroke-dashoffset | 2s | linear | infinite | static dashed line | `neo-topology-line` / `animate-neo-topology-dash` | `NeoTopology` |
| Core node ring | active route | scale + opacity (ping) | 1.5s | ease-out | infinite | static ring | `neo-animate-ping-ring` | `NeoTopology` |
| Power button connected | active state | pulse glow box-shadow | 2s | ease-in-out | infinite | static glow | `neo-animate-pulse-glow` | `NeoConnectionToggle` |
| Connecting dots (3) | connecting state | bounce Y stagger | 1s | ease-in-out | infinite | static dots visible | `neo-connecting-dots` | `NeoConnectionToggle` |
| Spin decorative ring | always (idle) | rotate 360° | 60s | linear | infinite | static ring | `neo-spin-ring` | `NeoConnectionToggle` |
| Scanline overlay | connected (desktop) | translateY | 8s | linear | infinite | hidden | `neo-scanline` | `NeoConnectionToggle` |
| Wizard progress fill | step active | glow pulse on bar | 2s | ease-in-out | infinite | static glow bar | `neo-wizard-progress-fill` | Setup wizard screen |
| [VERIFIED] badge | scan complete | opacity pulse | 2s | ease-in-out | infinite | solid text | `neo-verified-pulse` | Setup wizard screen |

---

### 1. Mobile — Main Connection

**Source:** `docs/design/mobile/stitch/prism-xray-client/01-main-connection/screen.html`

| Selector / Component | Trigger | Keyframes | Duration | Easing | Repeat | Reduced Motion | Production Utility | Neo* Target |
|---|---|---|---|---|---|---|---|---|
| `.btn-connect.active` | connected | `pulseGlow` (box-shadow + opacity) | 2s | cubic-bezier(0.4,0,0.6,1) | infinite | static glow | `neo-animate-pulse-glow` | `NeoConnectionToggle` |
| Decorative dashed ring | always | `spin` rotate | 60s | linear | infinite | static | `neo-spin-ring` | `NeoConnectionToggle` |
| `#mainConnectBtn` | hover | scale 1.05 | 300ms | default | once | no scale | `neo-hover-glow` + scale in wrapper | `NeoConnectionToggle` |
| `#mainConnectBtn` | active | scale 0.95 | 300ms | default | once | no scale | `neo-active-press` | `NeoConnectionToggle` |
| Connect icon/text | state change | color | 300ms | default | once | instant | transition in wrapper | `NeoConnectionToggle` |
| Active node card left bar | group-hover | bg color | default | default | once | instant | `neo-card-hover` | `NeoPanel` |
| Quick action buttons | hover | border-color | default | default | once | instant | `neo-hover-glow` | `NeoButton` |
| Quick action icon bg | group-hover | bg primary/20 | default | default | once | instant | group utility in `NeoPanel` | `NeoPanel` |
| Header account button | hover/active | color + scale 0.95 | 200ms | ease-out | once | no scale | `neo-interactive-press` | `NeoScreenFrame` |
| Bottom nav (active pill) | — / active | glow + scale 0.9 | 300ms | ease-out | tap | no scale | `neo-nav-pop` | `NeoBottomNav` |
| Bottom nav (inactive) | hover | color | 300ms | ease-out | once | instant | `neo-nav-pop` | `NeoBottomNav` |

---

### 2. Mobile — Subscription Settings

**Source:** `docs/design/mobile/stitch/prism-xray-client/02-subscription-settings/screen.html`

| Selector / Component | Trigger | Keyframes | Duration | Easing | Repeat | Reduced Motion | Production Utility | Neo* Target |
|---|---|---|---|---|---|---|---|---|
| Header signal/account icons | hover/active | color + scale 0.95 | 200ms | ease-out | once | no scale | `neo-interactive-press` | `NeoScreenFrame` |
| Search frame | focus-within | border + search icon color | 300ms | ease-out | once | static neon | `neo-focus-neon` | `NeoInputFrame` |
| Filter icon | hover | color | default | default | once | instant | color transition in wrapper | `NeoInputFrame` |
| Active subscription card overlay | group-hover | opacity 0→1 | default | default | once | hidden | `neo-card-hover` | `NeoPanel` |
| Active card bolt icon | active sub | `animate-pulse` | 2s (TW default) | ease-in-out | infinite | solid icon | `neo-status-pulse` | `NeoBadge` |
| Inactive card title | group-hover | color → primary-fixed | default | default | once | instant | `neo-card-hover` | `NeoPanel` |
| Inactive card | hover | bg surface-container | default | default | once | instant | `neo-hover-glow` | `NeoPanel` |
| Card action buttons | hover | color (primary/error) | default | default | once | instant | color in `NeoButton` | `NeoButton` |
| Desktop add button | hover/active | bg + scale 0.95 | default / 200ms | default | once | no scale | `neo-active-press` | `NeoButton` |
| Detail panel status dot | online | `animate-pulse` | 2s | ease-in-out | infinite | static glow | `neo-status-pulse` | `NeoBadge` |
| Terminal cursor in detail | live | `animate-pulse` on `_` | 2s | ease-in-out | infinite | solid | `neo-terminal-cursor` | `NeoTerminal` |
| Mobile FAB add | active | scale 0.9 | transform | default | once | no scale | `neo-fab-press` | `NeoButton` |
| Bottom nav | hover/active | color + scale 0.9 | 300ms | ease-out | tap | no scale | `neo-nav-pop` | `NeoBottomNav` |

---

### 3. Mobile — Bypass / Routing Network

**Source:** `docs/design/mobile/stitch/prism-xray-client/03-bypass-network/screen.html`

| Selector / Component | Trigger | Keyframes | Duration | Easing | Repeat | Reduced Motion | Production Utility | Neo* Target |
|---|---|---|---|---|---|---|---|---|
| Header nav icons | hover/active | color + scale 0.95 | 200ms | ease-out | once | no scale | `neo-interactive-press` | `NeoScreenFrame` |
| Topology flow segment (primary) | connected | `dash` translateX -100%→300% | 1.5s | linear | infinite | static segment | `neo-topology-line` (horizontal variant) | `NeoTopology` |
| Xray core node ring | active | `animate-ping` | 1.5s | ease-out | infinite | static ring | `neo-animate-ping-ring` | `NeoTopology` |
| Mode selector live dot | selected | `animate-pulse` + glow shadow | 2s | ease-in-out | infinite | static glow | `neo-status-pulse` | `NeoBadge` |
| Toggle track thumb | state | translate-x | transition-all | default | once | instant | `NeoSwitch` | `NeoSwitch` |
| Rule list rows | hover | border + bg | default | default | once | instant | `neo-hover-glow` | `NeoPanel` |
| Domain search input | focus | border + ring | transition-all | default | once | static focus ring | `neo-focus-neon` | `NeoInputFrame` |
| Add rule button | hover/active | border + color + scale 0.95 | default | default | once | no scale | `neo-interactive-press` | `NeoButton` |
| Bottom nav | hover/active | color + scale 0.9 | 300ms | ease-out | tap | no scale | `neo-nav-pop` | `NeoBottomNav` |

---

### 4. Mobile — Advanced Settings

**Source:** `docs/design/mobile/stitch/prism-xray-client/04-advanced-settings/screen.html`

| Selector / Component | Trigger | Keyframes | Duration | Easing | Repeat | Reduced Motion | Production Utility | Neo* Target |
|---|---|---|---|---|---|---|---|---|
| Header back/menu buttons | hover/active | color + scale 0.95 | 200ms | ease-out | once | no scale | `neo-interactive-press` | `NeoScreenFrame` |
| Preset glass buttons | hover | bg / border-color | default | default | once | instant | `neo-hover-glow` | `NeoButton` |
| Toggle switches (large) | checked | thumb translate-x | after:transition-all | default | once | instant | `NeoSwitch` | `NeoSwitch` |
| Log stream cursor `_` | live | `animate-pulse` | 2s | ease-in-out | infinite | solid cursor | `neo-terminal-cursor-pulse` | `NeoTerminal` |
| Settings rows | hover | bg surface-container | transition-colors | default | once | instant | `neo-hover-glow` | `NeoPanel` |
| Chevron row | group-hover | icon color → primary | transition-colors | default | once | instant | `neo-card-hover` | `NeoPanel` |
| Bottom nav | hover/active | color + scale 0.9 | 300ms | ease-out | tap | no scale | `neo-nav-pop` | `NeoBottomNav` |

---

### 5. Mobile — Setup Wizard

**Source:** `docs/design/mobile/stitch/prism-xray-client/05-setup-wizard/screen.html`

| Selector / Component | Trigger | Keyframes | Duration | Easing | Repeat | Reduced Motion | Production Utility | Neo* Target |
|---|---|---|---|---|---|---|---|---|
| Step indicator completed circle | step done | static `glow-active` box-shadow | — | — | — | preserved | glow via `NeoBadge` | `NeoBadge` |
| Progress connector fill | step 2 active | glow bar `shadow-[0_0_8px]` | 2s | ease-in-out | infinite | static bar | `neo-wizard-progress-fill` | Setup wizard wrapper |
| Active step circle | current | `glow-active` border | — | — | — | preserved | `NeoBadge` | `NeoBadge` |
| `[VERIFIED]` terminal text | scan running | `animate-pulse` opacity | 2s | ease-in-out | infinite | solid text | `neo-verified-pulse` | `NeoTerminal` |
| Skip button | hover/focus | bg + border + color | transition-colors | default | once | instant | `neo-hover-glow` | `NeoButton` |
| Next CTA | hover/focus | bg primary-fixed-dim + glow shadow | transition-colors | default | once | instant | `neo-hover-glow` | `NeoButton` |

---

### 6. Desktop — Main Connection

**Source:** `docs/design/desktop/01-main/screen.html`

| Selector / Component | Trigger | Keyframes | Duration | Easing | Repeat | Reduced Motion | Production Utility | Neo* Target |
|---|---|---|---|---|---|---|---|---|
| Brand title `.glitch-hover` | hover | `glitch` translate jitter | 0.2s | cubic-bezier(.25,.46,.45,.94) | infinite | no glitch | `neo-glitch-hover` | `DesktopApp` brand slot |
| Sidebar nav | hover | bg + text + icon scale 1.1 | transition-all / transform | default | once | no icon scale | `neo-nav-pop` + icon scale in `NeoSidebar` | `NeoSidebar` |
| Sidebar active item | — | static glow pill | — | — | — | preserved | active styles in `NeoSidebar` | `NeoSidebar` |
| Status bar live dot | core active | `animate-pulse` + shadow | 2s | ease-in-out | infinite | static glow | `neo-status-pulse` | `NeoBadge` |
| Power outer rings | group-hover | scale 1.15→1.2 / 1.3→1.35 | 500ms / 700ms | ease-out | once | no scale | wrapper in `NeoConnectionToggle` | `NeoConnectionToggle` |
| `.power-btn` | connected | box-shadow inset glow | transition all 0.3s | ease | state | static glow | `neo-animate-pulse-glow` | `NeoConnectionToggle` |
| Power button | group-hover | shadow 50px glow | default | default | once | static elevated glow | `neo-hover-glow-emphasis` | `NeoConnectionToggle` |
| Power icon `.icon-glow` | connected | text-shadow glow | transition 300ms | default | state | static text-shadow | `neo-text-glow-primary` | `NeoConnectionToggle` |
| Connecting dots `#loadingDots` | connecting JS state | bounce stagger 0/200/400ms | 1s | ease-in-out | infinite | static visible | `neo-connecting-dots` | `NeoConnectionToggle` |
| Telemetry SVG paths | live | `dash` stroke-dashoffset | 2s / 3s | linear | infinite | static dash | `neo-topology-line` | `NeoMetricTile` |
| Metric cards overlay | group-hover | opacity 0→1 | transition-opacity | default | once | hidden | `neo-card-hover` | `NeoMetricTile` |
| Mobile bottom nav | hover/active | color + scale 0.9 | 300ms | ease-out | tap | no scale | `neo-nav-pop` | `NeoBottomNav` |

---

### 7. Desktop — Subscriptions

**Source:** `docs/design/desktop/02-subscriptions/screen.html`

| Selector / Component | Trigger | Keyframes | Duration | Easing | Repeat | Reduced Motion | Production Utility | Neo* Target |
|---|---|---|---|---|---|---|---|---|
| Sidebar links | hover | color + bg | transition-colors | default | once | instant | `neo-hover-glow` | `NeoSidebar` |
| Sidebar status dot | system online | `animate-pulse` + shadow | 2s | ease-in-out | infinite | static glow | `neo-status-pulse` | `NeoSidebar` |
| Subscription card title | group-hover | color → primary-fixed | transition-colors | default | once | instant | `neo-card-hover` | `NeoPanel` |
| Card action buttons | hover | bg + border (error variant) | transition-colors | default | once | instant | `neo-hover-glow` | `NeoButton` |
| NEW SUBSCRIPTION header btn | hover | bg primary-fixed-dim | transition-colors | default | once | instant | `neo-hover-glow` | `NeoButton` |
| Mobile FAB | active | scale 0.9 | transition-transform | default | once | no scale | `neo-fab-press` | `NeoButton` |
| Bottom nav | hover/active | color + scale 0.9 | 300ms | ease-out | tap | no scale | `neo-nav-pop` | `NeoBottomNav` |

---

### 8. Desktop — Routing

**Source:** `docs/design/desktop/03-routing/screen.html`

| Selector / Component | Trigger | Keyframes | Duration | Easing | Repeat | Reduced Motion | Production Utility | Neo* Target |
|---|---|---|---|---|---|---|---|---|
| Sidebar links | hover | color + bg primary/5 | transition-colors | default | once | instant | `neo-hover-glow` | `NeoSidebar` |
| Topology panel gradient | group-hover | opacity 0→1 | 500ms | default | once | hidden | `neo-card-hover` | `NeoTopology` |
| `.topology-line` SVG | flow active | `dash` stroke-dashoffset -8 | 2s | linear | infinite | static dash | `neo-topology-line` | `NeoTopology` |
| Horizontal flow segment | flow active | `translateX` moving segment | 1.5s | linear | infinite | static line | `neo-topology-flow-segment` | `NeoTopology` |
| Xray core inner border | active | `animate-pulse` opacity 0.5 | 2s | ease-in-out | infinite | static border | `neo-animate-pulse-glow` | `NeoTopology` |
| Interface live dot (tun0) | up | `animate-pulse` + shadow | 2s | ease-in-out | infinite | static glow | `neo-status-pulse` | `NeoBadge` |
| Toggle labels | group-hover | text → primary-fixed | transition-colors | default | once | instant | `neo-card-hover` | `NeoSwitch` |
| Toggle thumb | checked | translate-x + glow inset | after:transition-all | default | once | instant | `NeoSwitch` | `NeoSwitch` |
| Table rows | hover | bg surface-container/50 | transition-colors | default | once | instant | `neo-hover-glow` | `NeoPanel` |
| Delete button column | group-hover | opacity 0→1 | transition-opacity | default | once | always visible | opacity utility in wrapper | `NeoPanel` |
| Search input | focus | border + ring primary | transition-all | default | once | static focus | `neo-focus-neon` | `NeoInputFrame` |
| Bottom nav | hover/active | color + scale 0.9 | 300ms | ease-out | tap | no scale | `neo-nav-pop` | `NeoBottomNav` |

---

### 9. Desktop — Setup Wizard

**Source:** `docs/design/desktop/04-setup-wizard/screen.html`

| Selector / Component | Trigger | Keyframes | Duration | Easing | Repeat | Reduced Motion | Production Utility | Neo* Target |
|---|---|---|---|---|---|---|---|---|
| Modal container | — | static `glow-border` | — | — | — | preserved | `NeoPanel` | `NeoPanel` |
| Active step badge (step 2) | current | static glow-border | — | — | — | preserved | `NeoBadge` | `NeoBadge` |
| Terminal log lines | append (implicit) | opacity fade-in | 300ms | default | once | instant | `neo-log-line-enter` | `NeoTerminal` |
| Status tag cards | — | static border glow | — | — | — | preserved | `NeoPanel` | `NeoPanel` |
| Back button | hover | color + border | transition-colors | default | once | instant | `neo-hover-glow` | `NeoButton` |
| Continue CTA | hover | bg primary-fixed-dim + glow | transition-colors | default | once | instant | `neo-hover-glow` | `NeoButton` |

---

### 10. Desktop — Advanced Settings

**Source:** `docs/design/desktop/05-advanced-settings/screen.html`

| Selector / Component | Trigger | Keyframes | Duration | Easing | Repeat | Reduced Motion | Production Utility | Neo* Target |
|---|---|---|---|---|---|---|---|---|
| `.log-line` (JS-appended) | new log | `fadeIn` opacity 0→1 | 0.3s | default | once | instant opacity 1 | `neo-log-line-enter` | `NeoTerminal` |
| Sidebar nav icons | group-hover | scale 1.1 | transition-transform | default | once | no scale | icon scale in `NeoSidebar` | `NeoSidebar` |
| Sidebar active (Advanced) | — | cyber-glow + shimmer gradient sweep | translate-x 1000ms | ease | hover | static glow | `neo-sidebar-active-shimmer` | `NeoSidebar` |
| Live status dot | streaming | `animate-pulse` | 2s | ease-in-out | infinite | static glow | `neo-status-pulse` | `NeoBadge` |
| Preset tab buttons | hover | color → primary | transition-colors | default | once | instant | `neo-hover-glow` | `NeoButton` |
| Terminal toolbar buttons | hover | bg + color | transition-colors | default | once | instant | `neo-hover-glow` | `NeoTerminal` |
| Kill switch card blur orb | group-hover | bg error/5→10 | transition-colors | default | once | instant | `neo-card-hover` | `NeoPanel` |
| Config row labels | group-hover | color → secondary-fixed | transition-colors | default | once | instant | `neo-card-hover` | `NeoPanel` |
| Toggle switches | checked | thumb translate-x | after:transition-all | default | once | instant | `NeoSwitch` | `NeoSwitch` |
| Mobile bottom nav | hover/active | color + scale 0.9 | 300ms | ease-out | tap | no scale | `neo-nav-pop` | `NeoBottomNav` |

---

### Wave 1 Implemented Utilities

| Utility Class | Tailwind Alias | Purpose |
|---|---|---|
| `neo-nav-pop` | — (interaction utility) | Bottom nav / sidebar tap feedback |
| `neo-connecting-dots` | `animate-neo-connecting-dot` | Staggered connecting indicator |
| `neo-status-pulse` | `animate-neo-status-pulse` | Live status dot |
| `neo-wizard-progress-fill` | `animate-neo-wizard-progress-glow` | Wizard connector glow segment |
| `neo-verified-pulse` | `animate-neo-verified-pulse` | [VERIFIED] scan badge |
| `neo-fab-press` | — | FAB press scale |
| `neo-interactive-press` | — | Header icon press |
| `neo-card-hover` | — | Card overlay + title color |
| `neo-log-line-enter` | `animate-neo-log-line-enter` | Terminal line append |
| `neo-focus-neon` | — | Input frame focus-within neon |

Pre-existing Wave 0 utilities: `neo-animate-pulse-glow`, `neo-animate-ping-ring`, `neo-topology-line`, `neo-terminal-cursor`, `neo-terminal-cursor-pulse`, `neo-scanline`, `neo-spin-ring`, `neo-hover-glow`, `neo-active-press`.

---

### Wave 2 Status

All previously deferred items are implemented in the centralized motion layer:

- `neo-glitch-hover` for desktop brand jitter
- `neo-sidebar-active-shimmer` for active sidebar sweep
- `neo-topology-flow-segment` for horizontal topology translateX flow

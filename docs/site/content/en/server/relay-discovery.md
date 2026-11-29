+++
title = "Publish relay discovery on your subscription"
description = "Enroll a 3x-ui or Xray subscription, route the two discovery requests with Nginx, and verify the relay binding."
weight = 20
+++

Give the subscriber their existing HTTPS subscription URL. Keep the subscription body as a standard VLESS list or supported Xray JSON. Fracture sends `Fracture-Discovery: 1` to that URL, reads the short-lived path in the `Fracture-Capabilities` response header, then fetches the relay configuration from the same HTTPS host. An ordinary Xray client still receives the original subscription.

```mermaid
sequenceDiagram
  participant C as Fracture
  participant N as Nginx HTTPS
  participant P as Relay publisher
  participant S as 3x-ui subscription
  C->>N: GET subscription + Fracture-Discovery
  N->>P: Forward request to 127.0.0.1:18191
  P->>S: Fetch original subscription
  S-->>P: Authorized subscription bytes
  P-->>N: Original bytes + Fracture-Capabilities
  N-->>C: Original bytes + relative ticket path
  C->>N: GET /_fracture/v1/capabilities/ticket
  N->>P: Forward ticket request
  P->>S: Confirm the subscription is still authorized
  P-->>N: Manifest with eligible profile and relay binding
  N-->>C: Manifest
```

## 1. Pick one subscription and its eligible profile

In 3x-ui, go to **Inbounds**, create a pilot client under a VLESS/REALITY **XHTTP stream-up** inbound, and copy that client's subscription URL. With standalone Xray, serve the client's VLESS URI as a one-line text response at a private per-subscriber HTTPS path. First verify the profile works directly. Configure the [Telemost creator and loopback Xray backend]({{< relref "telemost" >}}) using the same client and XHTTP/REALITY parameters.

This example assumes the public URL is `https://subs.example.net/sub/REPLACE_SUBSCRIBER_TOKEN`, the existing private 3x-ui subscription listener is `127.0.0.1:18080`, and Nginx terminates HTTPS. Replace the port and path with yours. If the issued URL has a query, keep it in `target` exactly as supplied. The Nginx `location` includes only the path. Keep a dedicated URL and client certificate per subscriber.

## 2. Calculate the inventory values

Build from a checkout containing the `--describe-subscription` command. Run the commands from that checkout in a private working directory context such as an admin checkout accessible only to you. Save the pilot's Telemost invitation as one line in `room.url`. Put the creator's public certificate in `creator.crt` and the pilot's certificate and key in `client.crt` and `client.key`. Use [the certificate steps]({{< relref "telemost" >}}) if they do not exist yet.

```bash
cargo build --locked --release -p relay-publisher
```

Download the subscription into a file. The command returns fingerprints using the same parser and eligibility rules as the publisher. It emits hashes and profile IDs without printing links or credentials. This example expects exactly one eligible profile. An empty list means the profile format or settings must be fixed first.

```bash
umask 077
origin='https://subs.example.net'
target='/sub/REPLACE_SUBSCRIBER_TOKEN'
revision=1

get_subscription() {
  printf 'url = "%s%s"\n' "$origin" "$target" |
    curl --config - --fail --silent --show-error \
      --header 'Accept-Encoding: identity' \
      --user-agent 'fracture-service/1.0' \
      --header 'Accept: application/json, text/plain;q=0.9, */*;q=0.1' "$@"
}

get_subscription --output subscription.body
./target/release/relay-publisher --describe-subscription subscription.body > fingerprints.json
jq -e '.profiles | length == 1' fingerprints.json
```

The digest covers the exact response body, including line breaks and Base64 wrapping. Serve identical, uncompressed bytes to the desktop and Android user agents if both are enrolled under this URL. Android uses `fracture-mobile/0.1`; use that user agent and `Accept: */*` in the check if reproducing an Android-only result. If 3x-ui varies the representation across clients, configure a stable format on the pilot URL or enroll separate URLs for different representations.

## 3. Generate and install the publisher config

The command below writes a complete inventory entry. Make `revision` greater than the last revision for this subscriber on every update. Keep the enrollment and binding expiry equal, at most 24 hours ahead and within the room and credential lifetimes. The example uses one hour. Starting the service at boot leaves the expiry unchanged. For ongoing use, schedule inventory regeneration with a higher revision before expiry. Expired enrollments leave Direct subscriptions usable.

```bash
expires_at=$(( $(date +%s) + 3600 ))
openssl x509 -in creator.crt -pubkey -noout |
  openssl pkey -pubin -outform DER |
  openssl dgst -sha256 -r | cut -d ' ' -f 1 > creator.spki

printf '%s\n' "$target" > subscription.target
jq --arg host "${origin#https://}" \
   --argjson revision "$revision" --argjson expiry "$expires_at" \
   --rawfile target subscription.target --rawfile room room.url \
   --rawfile pin creator.spki --rawfile cert client.crt --rawfile key client.key '
  {
    listen: "127.0.0.1:18191", upstream: "127.0.0.1:18080",
    origin_host: $host, ticket_ttl_secs: 30,
    subscriptions: [{
      subscriber_id: "pilot", target: ($target | rtrimstr("\n")),
      revision: $revision, expires_at: $expiry, subscription_digest,
      profiles: [.profiles[0] + {
        node_id: "xray-pilot", transports: [{
          binding_id: "telemost-pilot", wire_version: 1, expires_at: $expiry,
          provider: "telemost_sfu", parameters: {
            room_uri: ($room | rtrimstr("\n")),
            creator_spki_sha256: ($pin | rtrimstr("\n")),
            client_cert_pem: $cert, client_key_pem: $key
          }
        }]
      }]
    }]
  }' fingerprints.json > config.json
```

Copy the built binary, the inventory, and the [publisher unit](https://github.com/izevg/fracture/blob/main/deploy/relay/systemd/fracture-relay-publisher.service) to the VPS. On the VPS, from the directory with those files:

```bash
sudo install -D -m 0755 relay-publisher /usr/local/libexec/fracture/relay-publisher
sudo install -D -m 0600 config.json /etc/fracture/relay/publisher/config.json
sudo install -m 0644 fracture-relay-publisher.service /etc/systemd/system/
sudo sh -c 'umask 077; test -f /etc/fracture/relay/publisher/ticket-key ||
  openssl rand -out /etc/fracture/relay/publisher/ticket-key 32'
sudo systemctl daemon-reload
sudo systemctl start fracture-relay-publisher.service
sudo systemctl is-active fracture-relay-publisher.service
```

The service listens on loopback. It loads its inventory at startup. After replacing `config.json`, restart it to load the new revision. Keep the ticket key and configuration private: the configuration includes the subscriber's client key. The publisher checks the upstream subscription again before releasing that key. The per-subscriber URL grants access to this configuration and must remain private.

## 4. Route discovery on the subscription's HTTPS host

Add the map in Nginx's `http` context and the locations in the existing subscription `server` block. If an exact location for that subscriber already exists, merge this logic into it. The sample leaves every other subscription location intact. Do not pass these routes through a CDN cache.

```nginx
# nginx.conf: http { ... }
map $http_fracture_discovery $fracture_discovery {
    default 0;
    "1"     1;
}

# Existing HTTPS server { ... } for subs.example.net
location = /sub/REPLACE_SUBSCRIBER_TOKEN {
    access_log off;
    error_log /dev/null crit;
    proxy_cache off;
    gzip off;
    error_page 418 = @fracture_discovery;
    if ($fracture_discovery) { return 418; }
    proxy_pass http://127.0.0.1:18080;
    proxy_set_header Host $http_host;
    proxy_set_header X-Forwarded-Proto https;
    proxy_hide_header Fracture-Capabilities;
    proxy_ignore_headers X-Accel-Redirect;
}

location @fracture_discovery {
    access_log off;
    error_log /dev/null crit;
    proxy_cache off;
    gzip off;
    proxy_pass http://127.0.0.1:18191;
    proxy_set_header Host $http_host;
    proxy_ignore_headers X-Accel-Redirect;
}

location ^~ /_fracture/v1/capabilities/ {
    access_log off;
    error_log /dev/null crit;
    error_log /dev/null crit;
    proxy_cache off;
    gzip off;
    proxy_pass http://127.0.0.1:18191;
    proxy_set_header Host $http_host;
    proxy_ignore_headers X-Accel-Redirect;
}
```

The publisher forwards the complete subscription path and query unchanged to the subscription listener on `18080`. The listener must accept the public Host header and return HTTP 200 with the subscription body. Keep its port private. Verify and reload Nginx using `sudo nginx -t && sudo systemctl reload nginx`. [Deployment template with publisher outage handling](https://github.com/izevg/fracture/tree/main/deploy/relay/ingress)

## 5. Verify the subscription and discovery

Run this using the `get_subscription` function from step 2. Fetch the second URL immediately because the example ticket lives for 30 seconds. This check prints a Boolean and keeps response bodies, headers, and credentials in private local files.

```bash
get_subscription --dump-header legacy.headers --output legacy.body
get_subscription --header 'Fracture-Discovery: 1' \
  --dump-header discovery.headers --output discovery.body
cmp legacy.body discovery.body
if grep -qi '^Fracture-Capabilities:' legacy.headers; then
  printf '%s\n' 'unexpected discovery header on legacy request' >&2
  exit 1
fi

cap_path=$(awk 'tolower($1) == "fracture-capabilities:" {
  sub(/\r$/, "", $2); print $2
}' discovery.headers)
printf '%s\n' "$cap_path" | grep -Eq '^/_fracture/v1/capabilities/[a-f0-9]{64}$' || exit 1
printf 'url = "%s%s"\n' "$origin" "$cap_path" |
  curl --config - --fail --silent --show-error \
    --dump-header caps.headers --output caps.json
jq -e --slurpfile expected fingerprints.json '
  .schema_version == 1 and
  .subscription_digest == $expected[0].subscription_digest and
  .profiles[0].profile_identity == $expected[0].profiles[0].profile_identity and
  .profiles[0].outbound_digest == $expected[0].profiles[0].outbound_digest and
  .profiles[0].transports[0].provider == "telemost_sfu"
' caps.json
grep -qi '^Cache-Control:.*no-store' caps.headers
```

Now import the same HTTPS subscription in Fracture and select the eligible profile. Verify Direct first. On a test device with the direct endpoint unavailable, enable **Bypass blocking** and verify HTTPS through Fracture. Check that a legacy Xray client still connects directly. Start the [creator and publisher at boot]({{< relref "telemost" >}}) after the canary passes.

| What you see | What to check |
| --- | --- |
| HTTP 200 with no `Fracture-Capabilities` | The discovery header reached the correct Nginx location. The upstream response matches `subscription_digest` byte-for-byte, is uncompressed, and the enrollment has a current expiry. |
| HTTP 404 or 403 | The inventory `target` matches the exact path and query. The subscription remains available at the upstream. |
| Capabilities HTTP 410 or 409 | Request a new ticket. If the body changed, recalculate its digest and profile fingerprints, advance the revision, and restart the publisher. |
| Manifest has `profiles: []` | The enrolled identity and outbound digest must match one eligible XHTTP `stream-up` profile. Check for duplicates, `downloadSettings`, and changes to the URI or panel JSON. |
| Fracture sees the binding but the relay fails | Check Telemost guest admission, the creator's public-key pin, the client allowlist and the loopback Xray inbound. |

Remove private working copies of the response bodies and headers when you are done. Leave the installed root-only credential files in place for service restarts.

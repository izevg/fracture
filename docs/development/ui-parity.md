# UI parity

Scope: how desktop and mobile screens stay consistent, plus per-screen checklists. Visual rules live in [docs/design/DESIGN.md](../design/DESIGN.md); reference exports are under `docs/design/desktop` and `docs/design/mobile`.

## Rules

- Every user-visible capability exists on both shells unless the platform cannot support it (for example tray menu on mobile, VPN permission wizard on desktop).
- Both shells call the same IPC/Tauri command surface and render the same `StatusSnapshot`; only layout differs.
- A screen change updates the matching design export or states in the PR why it does not.
- Copy is user-facing: no internal jargon, no roadmap filler.

## Checking parity

1. Run the web mock: `pnpm -C apps/fracture-multiplatform dev` (http://localhost:1420), then compare desktop and mobile viewports against the design exports.
2. Run the UI tests: `pnpm -C apps/fracture-multiplatform test`.
3. On a device or emulator, run the Android rows of the smoke matrix in [manual-testing.md](manual-testing.md).

## Desktop checklist

Reference: `docs/design/desktop/manifest.json`

Категории по плану: layout, typography, colors, spacing, states, animations/interactions, responsive, empty/error/loading, source data.

### Global shell

| Category | Status | Notes |
|----------|--------|-------|
| Layout | ✓ | `NeoSidebar` + content column |
| Typography | ✓ | Russian nav labels, display title |
| Colors | ✓ | Neo-Vortex via `AppChrome` / tokens |
| Spacing | ✓ | sidebar w-20 lg:w-60 |
| States | ✓ | active nav pill/glow |
| Animations/interactions | ✓ | neo-nav-pop sidebar, group-hover icon scale |
| Responsive | ✓ | collapsed sidebar md+, expanded lg |
| Empty/error/loading | ✓ | bootstrap error → wizard dialog auto-open |
| Source data | N/A | shell only |

### 01-main — Connection (`DesktopConnectionScreen`)

| Category | Status | Notes |
|----------|--------|-------|
| Layout | ✓ | split toggle + topology / status panels |
| Typography | ✓ | HUD caps, code-sm status |
| Colors | ✓ | connected badge, error panel |
| Spacing | ✓ | grid-gutter |
| States | ✓ | read-only toggle from `StatusView`; disabled on bootstrap error |
| Animations/interactions | ✓ | NeoConnectionToggle rings, NeoBadge live dot, NeoMetricTile hover |
| Responsive | ✓ | md:flex-row split |
| Empty/error/loading | ✓ | displayError banner, `н/д` status/metrics |
| Source data | ✓ | `StatusView`, engine/service/proxy snapshot |

### 02-subscriptions (`DesktopSubscriptionsScreen`)

| Category | Status | Notes |
|----------|--------|-------|
| Layout | ✓ | elevated NeoPanel form |
| Typography | ✓ | headline + label-caps |
| Colors | ✓ | progress bar primary/error |
| Spacing | ✓ | p-6 panel |
| States | ✓ | busy, progress phases |
| Animations/interactions | ✓ | NeoPanel interactive progress card, transition bar |
| Responsive | ✓ | single column |
| Empty/error/loading | ✓ | last_error in metadata |
| Source data | ✓ | install/update IPC, meta profile_count |

### 03-routing (`DesktopRoutingScreen`)

| Category | Status | Notes |
|----------|--------|-------|
| Layout | ✓ | RulesEditor ×2 + network + bypass preview |
| Typography | ✓ | Russian section titles |
| Colors | ✓ | NeoPanel borders |
| Spacing | ✓ | gap-grid-gutter |
| States | ✓ | port validation, apply dialog |
| Animations/interactions | ✓ | NeoButton neo-active-press, NeoInputFrame focus-neon |
| Responsive | ✓ | sm:grid-cols-2 preview |
| Empty/error/loading | ✓ | bypass preview `—` when empty |
| Source data | ✓ | rules + network draft from hook |

### 04-setup-wizard (`DesktopSetupWizardScreen`)

| Category | Status | Notes |
|----------|--------|-------|
| Layout | ✓ | full-page steps + actions |
| Typography | ✓ | wizard caps, code paths |
| Colors | ✓ | step active/done glow |
| Spacing | ✓ | max-w-3xl |
| States | ✓ | macOS daemon badge, platform branches |
| Animations/interactions | ✓ | WizardStep active glow, neo-wizard-progress-fill connector |
| Responsive | ✓ | flex-wrap actions |
| Empty/error/loading | ✓ | bootstrap error panel |
| Source data | ✓ | macosDaemon, retry IPC |

### 05-advanced-settings (`DesktopAdvancedScreen`)

| Category | Status | Notes |
|----------|--------|-------|
| Layout | ✓ | TransportTuningPanel + paths |
| Typography | ✓ | Russian headings |
| Colors | ✓ | elevated panel |
| Spacing | ✓ | gap-grid-gutter |
| States | ✓ | busy on save |
| Animations/interactions | ✓ | NeoPanel neo-hover-glow, NeoButton press |
| Responsive | ✓ | stack |
| Empty/error/loading | ✓ | paths show `—` when missing |
| Source data | ✓ | tuningDraft, baselineConfig, openLogs |

### Cross-cutting

| Category | Status | Notes |
|----------|--------|-------|
| Data fidelity | ✓ | status poll, subscription progress, apply/save preserved |
| Localization | ✓ | Russian UI; HUD: VLESS, PING, RX, TX, XRAY_LOG_STREAM, SOCKS |
| components/ui | ✓ | no design-specific changes in this milestone |
| Build | ✓ | `pnpm build` in `apps/fracture-multiplatform` |

### Wizard UX

| Category | Status | Notes |
|----------|--------|-------|
| Full-page wizard | ✓ | sidebar footer «Мастер настройки» |
| Bootstrap dialog | ✓ | `ServiceSetupWizard` auto-opens on bootstrap error only |
| No double-open | ✓ | connection error CTA → full-page only, not dialog |

## Mobile checklist

Категории по плану: layout, typography, colors, spacing, states, animations/interactions, responsive, empty/error/loading, source data.

### connection — `01-main-connection`

| Category | Status | Notes |
|----------|--------|-------|
| Layout | ✓ | Split `NeoScreenFrame`, toggle + metrics left, node panel right |
| Typography | ✓ | Space Grotesk title, JetBrains HUD labels |
| Colors | ✓ | primary-fixed toggle, cyan/secondary metrics |
| Spacing | ✓ | grid-gutter, stack-gap tokens |
| States | ✓ | Toggle disabled; label «Недоступно» / «Отключено»; no fake connected |
| Animations/interactions | ✓ | NeoPanel interactive quick actions, NeoMetricTile hover overlay |
| Responsive | ✓ | split md+, terminal hidden on mobile |
| Empty/error/loading | ✓ | «Узел недоступен», runtime.message, metrics `—` |
| Source data | ✓ | `MobileRuntimeView`, preview/installResult profile_count |

### subscriptions — `02-subscription-settings`

| Category | Status | Notes |
|----------|--------|-------|
| Layout | ✓ | Form panel with source toggle, port, preview/install |
| Typography | ✓ | label-caps fields, code-sm values |
| Colors | ✓ | NeoPanel elevated, primary actions |
| Spacing | ✓ | container padding |
| States | ✓ | busy, port error, stored/restored badges |
| Animations/interactions | ✓ | NeoFab, NeoPanel interactive preview card, NeoInputFrame focus-neon |
| Responsive | ✓ | single column stack |
| Empty/error/loading | ✓ | validation toasts, skipped_errors count |
| Source data | ✓ | `useMobileApp` IPC preview/install |

### routing — `03-bypass-network`

| Category | Status | Notes |
|----------|--------|-------|
| Layout | ✓ | Topology + mode switches + TUN/per-app + permission steps |
| Typography | ✓ | section caps headers |
| Colors | ✓ | NeoTopology glow, switch primary |
| Spacing | ✓ | two-column md grid |
| States | ✓ | local UI toggles (not persisted) |
| Animations/interactions | ✓ | NeoTopology dash/ping/pulse, NeoSwitch transitions, NeoPanel hover |
| Responsive | ✓ | 1-col mobile, 2-col md |
| Empty/error/loading | ✓ | empty setup_steps → link to wizard |
| Source data | ✓ | `runtime.setup_steps`, Android settings IPC |

### advanced — `04-advanced-settings`

| Category | Status | Notes |
|----------|--------|-------|
| Layout | ✓ | Presets + protocol toggles + terminal + utilities |
| Typography | ✓ | XRAY_LOG_STREAM header (HUD) |
| Colors | ✓ | terminal primary/cyan/error lines |
| Spacing | ✓ | 8/4 column grid on lg |
| States | ✓ | local preset/toggle state |
| Animations/interactions | ✓ | neo-interactive-press utility rows, NeoTerminal showCursor |
| Responsive | ✓ | lg:col-span split |
| Empty/error/loading | ✓ | runtime block when null |
| Source data | ✓ | runtime diagnostics; toggles local until backend |

### setup-wizard — `05-setup-wizard`

| Category | Status | Notes |
|----------|--------|-------|
| Layout | ✓ | Centered wizard, progress rail, step list |
| Typography | ✓ | display title, wizard caps |
| Colors | ✓ | active step glow, success badges |
| Spacing | ✓ | max-w-2xl centered |
| States | ✓ | complete/incomplete/planned/manual per step |
| Animations/interactions | ✓ | NeoWizardProgress connector glow, neo-verified-pulse badges, showCursor |
| Responsive | ✓ | centered, sm:flex-row CTAs |
| Empty/error/loading | ✓ | empty steps message, refresh button |
| Source data | ✓ | `runtime.setup_steps`, `AndroidPermissionStatus` |

### Navigation

| Category | Status | Notes |
|----------|--------|-------|
| Bottom nav | ✓ | neo-nav-pop active pill/glow, active:scale-90 |
| Wizard access | ✓ | **Always** via header Wrench; accent when setup incomplete; CTAs on connection/advanced |

### Metrics (placeholders)

| Tile | Value | Indicator |
|------|-------|-----------|
| PING | — | title `н/д` |
| RX | — | title `н/д` |
| TX | — | title `н/д` |

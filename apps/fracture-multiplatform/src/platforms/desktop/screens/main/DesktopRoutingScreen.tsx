import { ContextEmptyPanel } from "@/features/settings";
import { RulesEditor } from "@/features/routing";
import { NeoButton, NeoInputFrame, NeoPanel, NeoScreenFrame } from "@/design-system/neo";
import { FeatureGateRow } from "@/features/profile";
import { Checkbox } from "@/shared/ui/form/checkbox";
import { Label } from "@/shared/ui/form/label";
import { Textarea } from "@/shared/ui/form/input";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { routingScreenSummary } from "@/shared/copy/emptyStates";
import { featureAvailability } from "@/features/profile";
import { validatePort } from "@/shared/validation/validation";

type Props = Pick<
  DesktopAppState,
  | "whitelist"
  | "setWhitelist"
  | "bypass"
  | "setBypass"
  | "networkDraft"
  | "setNetworkDraft"
  | "portError"
  | "setPortError"
  | "busy"
  | "bypassPreview"
  | "isMac"
  | "isWin"
  | "servicesToText"
  | "parseServicesText"
  | "handleApplyClick"
  | "handleSaveNetwork"
  | "capabilities"
  | "routingRulesAvailable"
  | "hasInstalledSubscription"
  | "setActiveScreen"
>;

export function DesktopRoutingScreen({
  whitelist,
  setWhitelist,
  bypass,
  setBypass,
  networkDraft,
  setNetworkDraft,
  portError,
  setPortError,
  busy,
  bypassPreview,
  isMac,
  isWin,
  servicesToText,
  parseServicesText,
  handleApplyClick,
  handleSaveNetwork,
  capabilities,
  routingRulesAvailable,
  hasInstalledSubscription,
  setActiveScreen,
}: Props) {
  const rulesSummary = routingScreenSummary(whitelist.length, bypass.length);
  const routingGate = featureAvailability(capabilities, "routing_rules");
  const routingBlocked = Boolean(hasInstalledSubscription && !routingRulesAvailable);

  if (!hasInstalledSubscription) {
    return (
      <NeoScreenFrame title="Маршрутизация">
        <ContextEmptyPanel
          title="Подписка не установлена"
          description="Правила маршрутизации доступны после импорта подписки с поддерживаемым профилем."
          primaryAction={{
            label: "Открыть подписки",
            onClick: () => setActiveScreen("subscriptions"),
          }}
        />
      </NeoScreenFrame>
    );
  }

  if (routingBlocked && routingGate) {
    return (
      <NeoScreenFrame title="Маршрутизация">
        <FeatureGateRow availability={routingGate} className="max-w-xl" />
      </NeoScreenFrame>
    );
  }

  return (
    <NeoScreenFrame title="Маршрутизация">
      <div className="flex w-full flex-col gap-grid-gutter">
        <p className="font-code-sm text-code-sm text-on-surface-variant">{rulesSummary}</p>

        <NeoPanel className="p-4 md:p-6">
          <RulesEditor
            title="Белый список"
            description="Локальные правила маршрутизации, включаемые в сгенерированный конфиг Xray."
            entries={whitelist}
            onChange={setWhitelist}
          />
        </NeoPanel>

        <NeoPanel className="p-4 md:p-6">
          <RulesEditor
            title="Обход"
            description="Прямая маршрутизация и исключения обхода ОС."
            entries={bypass}
            onChange={setBypass}
            defaultKind="cidr"
          />
        </NeoPanel>

        <div className="flex flex-wrap gap-2">
          <NeoButton disabled={busy} onClick={() => void handleApplyClick()}>
            Применить правила и конфиг
          </NeoButton>
        </div>

        <NeoPanel elevated className="p-4 md:p-6">
          <h2 className="mb-4 font-display text-headline-lg-mobile text-on-surface">
            Сетевые настройки
          </h2>
          <div className="space-y-4">
            <NeoInputFrame
              label="Локальный порт"
              type="number"
              min={1}
              max={65535}
              value={networkDraft.local_port}
              onChange={(e) => {
                const port = Number.parseInt(e.target.value, 10);
                setNetworkDraft((d) => ({ ...d, local_port: port }));
                setPortError(validatePort(port));
              }}
              frameClassName={portError ? "border-error/50" : undefined}
            />
            {portError && (
              <p className="text-xs text-error">{portError}</p>
            )}

            {isMac && (
              <div className="space-y-2">
                <Label className="font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant">
                  Управляемые сетевые службы (macOS)
                </Label>
                <Textarea
                  rows={3}
                  value={servicesToText(networkDraft.managed_network_services)}
                  onChange={(e) =>
                    setNetworkDraft((d) => ({
                      ...d,
                      managed_network_services: parseServicesText(e.target.value),
                    }))
                  }
                  placeholder="Wi-Fi"
                  className="border-outline-variant/30 bg-surface-container-low font-code-sm"
                />
              </div>
            )}

            {isWin && (
              <div className="flex items-center gap-2">
                <Checkbox
                  id="manage-winhttp"
                  checked={networkDraft.manage_winhttp}
                  onCheckedChange={(checked) =>
                    setNetworkDraft((d) => ({
                      ...d,
                      manage_winhttp: checked === true,
                    }))
                  }
                />
                <Label htmlFor="manage-winhttp" className="font-body-md text-body-md">
                  Управлять прокси WinHTTP (Windows)
                </Label>
              </div>
            )}

            <NeoButton disabled={busy} onClick={() => void handleSaveNetwork()}>
              Сохранить сетевые настройки
            </NeoButton>
          </div>
        </NeoPanel>

        <NeoPanel className="p-4 md:p-6">
          <h2 className="mb-4 font-display text-headline-lg-mobile text-on-surface">
            Предпросмотр bypass
          </h2>
          <div className="grid gap-4 sm:grid-cols-2">
            <div>
              <h4 className="mb-2 font-label-caps text-label-caps uppercase text-on-surface-variant">
                Предпросмотр обхода ОС
              </h4>
              <pre className="rounded-lg border border-outline-variant/20 bg-surface-container-low p-3 font-code-sm text-code-sm whitespace-pre-wrap">
                {bypassPreview}
              </pre>
            </div>
            <div>
              <h4 className="mb-2 font-label-caps text-label-caps uppercase text-on-surface-variant">
                Предпросмотр прямой маршрутизации
              </h4>
              <pre className="rounded-lg border border-outline-variant/20 bg-surface-container-low p-3 font-code-sm text-code-sm whitespace-pre-wrap">
                {bypassPreview}
              </pre>
            </div>
          </div>
        </NeoPanel>
      </div>
    </NeoScreenFrame>
  );
}

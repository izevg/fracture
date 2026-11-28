import { NeoPanel } from "@/design-system/neo";
import type { TunnelDnsDegraded, TunnelStatus } from "@/types";

interface Props {
  tunnel: TunnelStatus | null | undefined;
}

function Row({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-baseline justify-between gap-3">
      <dt className="text-on-surface-variant">{label}</dt>
      <dd className="font-code-sm text-on-surface">{value}</dd>
    </div>
  );
}

const DNS_DEGRADED_TEXT: Record<TunnelDnsDegraded, string> = {
  no_dns_servers: "DNS: системный (нет DNS туннеля)",
  no_managed_service: "DNS: системный (нет сетевых служб)",
};

const yesNo = (value: boolean) => (value ? "да" : "нет");

/** Live adapter state; rendered only while the service reports mode=tunnel. */
export function TunnelStatusPanel({ tunnel }: Props) {
  return (
    <NeoPanel className="p-4 md:p-6" aria-label="Статус туннеля">
      <h2 className="mb-3 font-display text-lg text-on-surface">Туннель</h2>
      {tunnel ? (
        <dl className="space-y-2 text-sm">
          <Row label="Интерфейс" value={tunnel.interface ?? "—"} />
          <Row label="Маршруты применены" value={yesNo(tunnel.routes_applied)} />
          <Row label="DNS переопределён" value={yesNo(tunnel.dns_overridden)} />
          <Row label="Физический интерфейс" value={tunnel.physical_interface ?? "—"} />
          {tunnel.dns_degraded ? (
            <p className="pt-1 text-on-surface-variant">{DNS_DEGRADED_TEXT[tunnel.dns_degraded]}</p>
          ) : null}
          {tunnel.last_error ? (
            <p className="pt-1 text-error" role="alert">
              {tunnel.last_error}
            </p>
          ) : null}
        </dl>
      ) : (
        <p className="text-sm text-on-surface-variant">Туннель ещё не поднят.</p>
      )}
    </NeoPanel>
  );
}

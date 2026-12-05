import { NeoTerminal, useLogStream, useMetricsStream } from "@/features/telemetry";
import { isTelemetryActive } from "@/shared/connection/phase";
import { logsEmptyHint } from "@/shared/format/metric";
import type { UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";

export function MobileLogPanel({ app, readOnly = false }: { app: UseMobileAppReturn; readOnly?: boolean }) {
  const log = useLogStream({ platform: "mobile" });
  const connected = isTelemetryActive(app.connectionPhase);
  const metrics = useMetricsStream({ platform: "mobile", connected, sessionKey: app.vpnStatus?.session_id ?? undefined });

  return (
    <div data-mobile-terminal="" className="min-w-0">
      <NeoTerminal
        className="h-full min-h-[290px]"
        header="XRAY_LOG_STREAM"
        events={log.events}
        toolbar="compact"
        autoScroll
        autoScrollLocked={log.autoScrollLocked}
        onAutoScrollLockedChange={log.setAutoScrollLocked}
        onCopySanitized={readOnly ? undefined : log.copySanitizedLines}
        sessionId={app.vpnStatus?.session_id ?? metrics.snapshot?.session_id}
        sessionStartedAtMs={metrics.snapshot?.connected_since}
        emptyMessage={logsEmptyHint({ connected, hasLogError: Boolean(log.error), hasEvents: log.events.length > 0 })}
      />
    </div>
  );
}

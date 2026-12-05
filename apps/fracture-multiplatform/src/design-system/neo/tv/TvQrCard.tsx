import { type ReactNode, useMemo } from "react";

import { cn } from "@/shared/ui/utils";

import { encodeQrMatrix } from "./qrMatrix";

export interface TvQrCardProps {
  url: string;
  code: string;
  status?: ReactNode;
  className?: string;
}

function qrGraphic(url: string) {
  try {
    const matrix = encodeQrMatrix(url);
    const path = matrix.flatMap((row, y) => row.flatMap((dark, x) => dark ? `M${x} ${y}h1v1h-1z` : [])).join("");
    return { size: matrix.length, path };
  } catch (error) {
    if (!(error instanceof RangeError)) throw error;
    return null;
  }
}

export function TvQrCard({ url, code, status = "Ожидаем передачу с телефона…", className }: TvQrCardProps) {
  const graphic = useMemo(() => url ? qrGraphic(url) : null, [url]);
  const pairingCode = code.replace(/^(\d{3})(\d{3})$/, "$1-$2");

  return (
    <section className={cn("flex min-w-0 flex-col items-center justify-center gap-5 rounded-xl border border-[color:var(--tv-border-crisp)] bg-surface-container p-8 text-center", className)}>
      {graphic && (
        <svg
          role="img"
          aria-label="QR-код для импорта подписки"
          width="220"
          height="220"
          viewBox={`0 0 ${graphic.size} ${graphic.size}`}
          className="h-auto max-w-full rounded-xl bg-white"
        >
          <rect width={graphic.size} height={graphic.size} fill="white" />
          <path d={graphic.path} fill="black" shapeRendering="crispEdges" />
        </svg>
      )}
      <div className="flex flex-col gap-1 font-code">
        <span className="text-base uppercase text-on-surface-variant">Код сопряжения</span>
        <span className="text-2xl leading-tight tracking-widest text-primary-fixed tabular-nums">{pairingCode}</span>
      </div>
      <p role="status" className="font-code text-base text-tertiary-fixed">
        {url && !graphic ? "Ссылка слишком длинная для QR-кода" : status}
      </p>
    </section>
  );
}

import { Input } from "@/shared/ui/form/input";
import { NeoButton, NeoSwitch } from "@/design-system/neo";
import {
  TUNNEL_MTU_MAX,
  TUNNEL_MTU_MIN,
  type TunnelSettingsErrors,
} from "@/shared/validation/validation";
import type { TunnelSettings } from "@/types";

interface Props {
  value: TunnelSettings;
  errors: TunnelSettingsErrors;
  onChange: (next: TunnelSettings) => void;
  disabled?: boolean;
}

function FieldError({ id, message }: { id: string; message: string | null }) {
  return message ? (
    <p id={id} className="mt-1 text-xs text-error" role="alert">
      {message}
    </p>
  ) : null;
}

interface ListEditorProps {
  idPrefix: string;
  label: string;
  items: string[];
  errors: Array<string | null>;
  placeholder: string;
  addLabel: string;
  disabled?: boolean;
  onChange: (items: string[]) => void;
}

function ListEditor({
  idPrefix,
  label,
  items,
  errors,
  placeholder,
  addLabel,
  disabled,
  onChange,
}: ListEditorProps) {
  return (
    <fieldset className="space-y-2">
      <legend className="font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant">
        {label}
      </legend>
      {items.map((item, index) => {
        const errorId = `${idPrefix}-err-${index}`;
        return (
          <div key={index}>
            <div className="flex gap-2">
              <Input
                aria-label={`${label} ${index + 1}`}
                aria-invalid={errors[index] ? true : undefined}
                aria-describedby={errors[index] ? errorId : undefined}
                value={item}
                placeholder={placeholder}
                disabled={disabled}
                onChange={(e) => {
                  const next = [...items];
                  next[index] = e.target.value;
                  onChange(next);
                }}
              />
              <NeoButton
                variant="ghost"
                size="sm"
                disabled={disabled}
                aria-label={`Удалить ${label} ${index + 1}`}
                onClick={() => onChange(items.filter((_, i) => i !== index))}
              >
                ✕
              </NeoButton>
            </div>
            <FieldError id={errorId} message={errors[index] ?? null} />
          </div>
        );
      })}
      <NeoButton
        variant="secondary"
        size="sm"
        disabled={disabled}
        onClick={() => onChange([...items, ""])}
      >
        {addLabel}
      </NeoButton>
    </fieldset>
  );
}

export function TunnelSettingsPanel({ value, errors, onChange, disabled }: Props) {
  return (
    <div className="space-y-5">
      <div>
        <label
          htmlFor="tunnel-mtu"
          className="font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant"
        >
          MTU ({TUNNEL_MTU_MIN}–{TUNNEL_MTU_MAX})
        </label>
        <Input
          id="tunnel-mtu"
          type="number"
          inputMode="numeric"
          className="mt-1 max-w-40"
          value={Number.isNaN(value.mtu) ? "" : value.mtu}
          aria-invalid={errors.mtu ? true : undefined}
          aria-describedby={errors.mtu ? "tunnel-mtu-err" : undefined}
          disabled={disabled}
          onChange={(e) => onChange({ ...value, mtu: e.target.valueAsNumber })}
        />
        <FieldError id="tunnel-mtu-err" message={errors.mtu} />
      </div>

      <div className="flex items-center justify-between gap-3">
        <label
          htmlFor="tunnel-ipv6"
          className="font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant"
        >
          IPv6 в туннеле
        </label>
        <NeoSwitch
          id="tunnel-ipv6"
          checked={value.ipv6}
          disabled={disabled}
          onCheckedChange={(ipv6) => onChange({ ...value, ipv6 })}
        />
      </div>

      <div>
        <ListEditor
          idPrefix="tunnel-dns"
          label="DNS-сервер"
          items={value.dns_servers}
          errors={errors.dns}
          placeholder="1.1.1.1"
          addLabel="Добавить DNS"
          disabled={disabled}
          onChange={(dns_servers) => onChange({ ...value, dns_servers })}
        />
        <FieldError id="tunnel-dns-list-err" message={errors.dnsList} />
      </div>

      <ListEditor
        idPrefix="tunnel-bypass"
        label="Обход (CIDR)"
        items={value.bypass_cidrs}
        errors={errors.bypass}
        placeholder="192.168.0.0/16"
        addLabel="Добавить CIDR"
        disabled={disabled}
        onChange={(bypass_cidrs) => onChange({ ...value, bypass_cidrs })}
      />
    </div>
  );
}

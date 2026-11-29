// SPDX-License-Identifier: AGPL-3.0-or-later

export function Switch({
  id,
  checked,
  disabled,
  label,
  onChange,
}: {
  id?: string;
  checked: boolean;
  disabled?: boolean;
  label?: string;
  onChange: (checked: boolean) => void;
}) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      className={checked ? "proSwitch on" : "proSwitch"}
      onClick={(e) => {
        e.stopPropagation();
        if (!disabled) onChange(!checked);
      }}
    >
      <span className="proSwitchThumb" />
    </button>
  );
}

export function SwitchRow({
  title,
  description,
  checked,
  disabled,
  compact,
  onChange,
}: {
  title: string;
  description?: string;
  checked: boolean;
  disabled?: boolean;
  compact?: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <div
      className={[
        "proSwitchRow",
        compact ? "compact" : "",
        disabled ? "disabled" : "",
      ]
        .filter(Boolean)
        .join(" ")}
      onClick={() => {
        if (!disabled) onChange(!checked);
      }}
    >
      <div className="proSwitchText">
        <div className="proSwitchTitle">{title}</div>
        {description && <div className="proSwitchDesc">{description}</div>}
      </div>
      <Switch checked={checked} disabled={disabled} label={title} onChange={onChange} />
    </div>
  );
}

import React from 'react';
import { Switch, Checkbox, Slider, Tooltip } from '@base-ui/react';
import { Check, Minus, ChevronDown } from 'lucide-react';

/** Animated numeric readout via NumberFlow (custom element, update(value) API). */
export function Num({ value }) {
  const ref = React.useRef(null);
  React.useEffect(() => {
    if (ref.current) ref.current.update(value ?? 0);
  }, [value]);
  return <number-flow ref={ref} className="num" />;
}

/** Tooltip following RECIPES.md (trigger-anchored origin, scale 0.97, shared instant grouping). */
export function Tip({ label, children, side = 'bottom' }) {
  if (!label) return children;
  return (
    <Tooltip.Root>
      <Tooltip.Trigger render={children} />
      <Tooltip.Portal>
        <Tooltip.Positioner sideOffset={6} side={side} className="tooltip-positioner">
          <Tooltip.Popup className="tooltip-popup">{label}</Tooltip.Popup>
        </Tooltip.Positioner>
      </Tooltip.Portal>
    </Tooltip.Root>
  );
}

export function ToggleSwitch({ checked, onChange, label, disabled }) {
  return (
    <Switch.Root
      checked={!!checked}
      onCheckedChange={(v) => onChange(v)}
      aria-label={typeof label === 'string' ? label : undefined}
      disabled={disabled}
      className="switch-root"
    >
      <Switch.Thumb className="switch-thumb" />
    </Switch.Root>
  );
}

export function AppCheckbox({ checked, indeterminate = false, onChange, label, id }) {
  return (
    <Checkbox.Root
      id={id}
      checked={!!checked}
      indeterminate={indeterminate}
      onCheckedChange={(v) => onChange(v)}
      aria-label={label}
      className="checkbox-root"
    >
      <Checkbox.Indicator keepMounted className="checkbox-indicator">
        {indeterminate ? (
          <Minus size={12} strokeWidth={3} />
        ) : (
          <Check size={12} strokeWidth={3} />
        )}
      </Checkbox.Indicator>
    </Checkbox.Root>
  );
}

export function TextInput({ value, onChange, type = 'text', placeholder = '', mono = false, width, ariaLabel }) {
  return (
    <input
      type={type}
      value={value ?? ''}
      placeholder={placeholder}
      aria-label={ariaLabel}
      onChange={(e) => onChange(e.target.value)}
      className={`input${mono ? ' mono-input' : ''}`}
      style={width ? { width } : undefined}
      spellCheck={false}
      autoComplete="off"
    />
  );
}

export function TextArea({ value, onChange, placeholder = '', mono = false, rows = 3, ariaLabel }) {
  return (
    <textarea
      value={value ?? ''}
      placeholder={placeholder}
      aria-label={ariaLabel}
      rows={rows}
      onChange={(e) => onChange(e.target.value)}
      className={`input${mono ? ' mono-input' : ''}`}
      style={{ width: '100%' }}
      spellCheck={false}
      autoComplete="off"
    />
  );
}

export function SelectInput({ value, onChange, options, width, ariaLabel }) {
  return (
    <div className="select-wrap">
      <select
        className="input"
        value={value}
        aria-label={ariaLabel}
        onChange={(e) => onChange(e.target.value)}
        style={width ? { width } : undefined}
      >
        {options.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
      <ChevronDown className="chev" size={13} strokeWidth={2} />
    </div>
  );
}

export function Group({ label, children }) {
  return (
    <section>
      {label && <h3 className="group-label">{label}</h3>}
      <div className="group-card">{children}</div>
    </section>
  );
}

export function SwitchRow({ label, desc, badge, checked, onChange, control }) {
  return (
    <div className="group-row">
      <div className="row-text">
        <div className="row-label" style={{ display: 'flex', alignItems: 'center' }}>
          {badge}
          <span>{label}</span>
        </div>
        {desc && <div className="row-desc">{desc}</div>}
      </div>
      <div className="row-control">
        {control || <ToggleSwitch label={typeof label === 'string' ? label : undefined} checked={checked} onChange={onChange} />}
      </div>
    </div>
  );
}

export function FieldRow({ label, desc, children, stack = false }) {
  return (
    <div className={`group-row${stack ? ' stack' : ''}`}>
      <div className="row-text">
        <div className="row-label">{label}</div>
        {desc && <div className="row-desc">{desc}</div>}
      </div>
      <div className="row-control">{children}</div>
    </div>
  );
}

export function SpeedSlider({ value, onChange }) {
  return (
    <Slider.Root
      className="slider-root"
      value={value}
      min={1}
      max={2}
      step={0.1}
      onValueChange={(v) => onChange(Number(v))}
      aria-label="视频倍速"
    >
      <Slider.Control className="slider-control">
        <Slider.Track className="slider-track">
          <Slider.Indicator className="slider-indicator" />
          <Slider.Thumb className="slider-thumb" />
        </Slider.Track>
      </Slider.Control>
    </Slider.Root>
  );
}

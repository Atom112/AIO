/**
 * Number stepper input with themed ±1 arrows
 *
 * The WebView-native number spinners are solid triangles that clash with the acrylic theme,
 * and self-drawn ::-webkit-inner-spin-button backgrounds do not render in WebView2.
 * Native arrows are therefore hidden globally in the "Number input" section of index.css;
 * this component draws the stepper arrows as thin chevrons matching the app icon style.
 *
 * Arrow clicks / keyboard up-down keys / typed input are all clamped to [min, max];
 * the arrow buttons stay out of the tab order and prevent default on mousedown to keep input focus.
 */
import { Component, createEffect, createSignal } from 'solid-js';
import Icon from './Icon';

const inputClass =
  'w-full h-[30px] pl-2 pr-5 rounded-md text-sm text-right bg-[rgba(var(--overlay-rgb),0.05)] border border-[rgba(var(--border-rgb),0.1)] focus:outline-none focus:border-[rgba(var(--primary-rgb),0.5)]';

const stepBtnClass =
  'flex items-center justify-center h-[10px] bg-transparent border-none p-0 cursor-pointer transition-colors duration-200 text-[rgba(var(--text-base-rgb),0.5)] hover:text-[rgba(var(--text-base-rgb),0.9)]';

const NumberInput: Component<{
  value: number;
  min: number;
  max: number;
  onInput: (value: number) => void;
  /** Fallback value used when input is invalid (empty/non-numeric); defaults to min */
  fallback?: number;
  /** Label shown instead of the raw value while it equals `min` (e.g. -1 = unlimited) */
  minLabel?: string;
  /** Container width class; defaults to w-[84px] */
  class?: string;
}> = (props) => {
  const [focused, setFocused] = createSignal(false);
  const [draft, setDraft] = createSignal('');
  createEffect(() => setDraft(String(props.value)));

  const clamp = (raw: number) =>
    Number.isFinite(raw)
      ? Math.min(props.max, Math.max(props.min, Math.round(raw)))
      : (props.fallback ?? props.min);
  return (
    <div class={`relative ${props.class ?? 'w-[84px]'}`}>
      <input
        type="text"
        inputMode="numeric"
        class={inputClass}
        value={
          !focused() && props.minLabel && props.value === props.min
            ? props.minLabel
            : focused()
              ? draft()
              : String(props.value)
        }
        onFocus={(e) => {
          const input = e.currentTarget;
          setFocused(true);
          setDraft(String(props.value));
          queueMicrotask(() => input.select());
        }}
        onBlur={() => {
          setFocused(false);
          setDraft(String(props.value));
        }}
        onInput={(e) => {
          const raw = e.currentTarget.value;
          // Cleared field -> fallback (Number('') is 0, which would otherwise masquerade as a real value)
          if (raw.trim() === '') {
            setDraft('');
            props.onInput(props.fallback ?? props.min);
            return;
          }
          const n = Number(raw);
          // Partial numeric input (e.g. a lone "-"): keep the draft so the user
          // can finish typing a negative value without the field resetting
          if (!Number.isFinite(n)) {
            setDraft(raw);
            return;
          }
          setDraft(raw);
          props.onInput(clamp(n));
        }}
        onKeyDown={(e) => {
          if (e.key === 'ArrowUp') {
            e.preventDefault();
            props.onInput(clamp(props.value + 1));
          } else if (e.key === 'ArrowDown') {
            e.preventDefault();
            props.onInput(clamp(props.value - 1));
          }
        }}
      />
      <div class="absolute right-1.5 top-1/2 -translate-y-1/2 flex flex-col">
        <button
          type="button"
          tabIndex={-1}
          class={stepBtnClass}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => props.onInput(clamp(props.value + 1))}
        >
          <Icon name="chevron-up" size={9} />
        </button>
        <button
          type="button"
          tabIndex={-1}
          class={stepBtnClass}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => props.onInput(clamp(props.value - 1))}
        >
          <Icon name="chevron-down" size={9} />
        </button>
      </div>
    </div>
  );
};

export default NumberInput;

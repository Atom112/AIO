/**
 * Capability consent dialog for registry installs.
 *
 * The bridge authorizes against the granted set, so this dialog is the actual security
 * boundary: what the user leaves unchecked will be denied at runtime. Capabilities the app
 * has not been granted before are marked, because an update that widens access must not look
 * like a routine "install".
 */
import { Component, For, Show, createSignal, untrack } from 'solid-js';
import { t } from '../../core/i18n';
import { btnPrimaryOutlineSm, btnSecondarySm } from '../../shared/components/buttonStyles';
import Icon from '../../shared/components/Icon';
import Checkbox from '../../shared/components/Checkbox';
import type { PreparedApp } from '../../core/api/apps';

const AppConsentDialog: Component<{
  prepared: PreparedApp;
  busy: boolean;
  onCancel: () => void;
  onConfirm: (capabilities: string[]) => void;
}> = (props) => {
  // One-shot snapshot at mount: consent starts from "everything declared", and later list
  // changes (a new prepare) remount the dialog instead of mutating the selection.
  const [selected, setSelected] = createSignal<string[]>(
    untrack(() => [...props.prepared.capabilities]),
  );

  const toggle = (capability: string): void => {
    setSelected((current) =>
      current.includes(capability)
        ? current.filter((item) => item !== capability)
        : [...current, capability],
    );
  };

  // The i18n keys are a literal union, so dynamic key construction is not allowed; an
  // explicit map keeps unknown capability ids falling back to their raw name.
  const capabilityLabels: Record<string, () => string> = {
    'ai.chat': () => t('apps.cap.ai.chat'),
    'ai.embed': () => t('apps.cap.ai.embed'),
    'ai.image': () => t('apps.cap.ai.image'),
    'storage.kv': () => t('apps.cap.storage.kv'),
    'storage.file': () => t('apps.cap.storage.file'),
    'vector.self': () => t('apps.cap.vector.self'),
    'net.fetch': () => t('apps.cap.net.fetch'),
    'import.file': () => t('apps.cap.import.file'),
    'export.file': () => t('apps.cap.export.file'),
    'ui.notify': () => t('apps.cap.ui.notify'),
    'ui.openLink': () => t('apps.cap.ui.openLink'),
    'ui.theme': () => t('apps.cap.ui.theme'),
  };
  const capabilityLabel = (capability: string): string =>
    capabilityLabels[capability]?.() ?? capability;

  return (
    <div class="fixed inset-0 z-[2000] flex items-center justify-center bg-black/25">
      <div
        class="w-[560px] max-h-[80vh] overflow-y-auto rounded-xl p-4 flex flex-col gap-3"
        style={{
          background: 'var(--dialog-bg)',
          'backdrop-filter': 'var(--popup-blur)',
          border: '1px solid var(--border-dim)',
        }}
      >
        <div class="flex items-center gap-2">
          <Icon name="lock" size={15} class="text-pri" />
          <span class="text-sm font-semibold text-[rgba(var(--text-base-rgb),0.85)]">
            {t('apps.consent.title', {
              name:
                props.prepared.name['zh-CN'] || props.prepared.name['en-US'] || props.prepared.id,
            })}
          </span>
        </div>
        <div class="text-[11px]" style={{ color: 'rgba(var(--text-base-rgb),0.6)' }}>
          {`${props.prepared.id} · ${t('apps.version', { version: props.prepared.version })}`}
        </div>
        <div class="text-xs text-[rgba(var(--text-base-rgb),0.65)] whitespace-pre-wrap">
          {props.prepared.description['zh-CN'] ||
            props.prepared.description['en-US'] ||
            t('apps.detail.noDescription')}
        </div>

        <div>
          <div class="text-[11px] mb-1.5" style={{ color: 'rgba(var(--text-base-rgb),0.6)' }}>
            {t('apps.consent.capabilities')}
          </div>
          <div class="flex flex-col gap-1.5">
            <For each={props.prepared.capabilities}>
              {(capability) => (
                <div class="flex items-center gap-2 rounded-lg border border-[var(--border-dim)] bg-[rgba(var(--overlay-rgb),0.03)] px-2.5 py-1.5">
                  <Checkbox
                    checked={selected().includes(capability)}
                    onChange={() => toggle(capability)}
                  >
                    <span class="text-xs text-[rgba(var(--text-base-rgb),0.8)]">
                      {capabilityLabel(capability)}
                    </span>
                    <span class="text-[10px] font-mono text-[rgba(var(--text-base-rgb),0.45)]">
                      {capability}
                    </span>
                    <Show when={props.prepared.newCapabilities.includes(capability)}>
                      <span class="text-[10px] rounded px-1 py-px bg-[rgba(var(--overlay-rgb),0.06)] text-warn">
                        {t('apps.consent.newCapability')}
                      </span>
                    </Show>
                  </Checkbox>
                </div>
              )}
            </For>
          </div>
          <div class="text-[11px] mt-2" style={{ color: 'rgba(var(--text-base-rgb),0.55)' }}>
            {t('apps.consent.note')}
          </div>
        </div>

        <div class="flex justify-end gap-2 pt-1">
          <button class={btnSecondarySm} onClick={() => props.onCancel()}>
            {t('common.cancel')}
          </button>
          <button
            class={btnPrimaryOutlineSm}
            disabled={props.busy}
            onClick={() => props.onConfirm(selected())}
          >
            {props.prepared.installedVersion ? t('apps.consent.update') : t('apps.consent.allow')}
          </button>
        </div>
      </div>
    </div>
  );
};

export default AppConsentDialog;

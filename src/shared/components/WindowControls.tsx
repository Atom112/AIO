/**
 * @file WindowControls.tsx
 * @description Frameless-window controls pinned to the window's top-right corner.
 * The app has no top navigation bar anymore; this is the only global chrome that
 * must stay reachable (decorations are disabled in Tauri).
 */
import { Component, createSignal, onMount } from 'solid-js';
import { Window } from '@tauri-apps/api/window';
import Icon from './Icon';
import { btnIcon } from './buttonStyles';
import { t } from '../../core/i18n';

const appWindow = new Window('main');

const WindowControls: Component = () => {
  const [isMaximized, setIsMaximized] = createSignal(false);

  onMount(async () => {
    setIsMaximized(await appWindow.isMaximized());
    const unlisten = await appWindow.onResized(async () => {
      setIsMaximized(await appWindow.isMaximized());
    });
    return () => unlisten();
  });

  return (
    <div class="fixed top-0 right-0 z-[2000] h-10 flex items-end px-2 [app-region:no-drag]">
      <div class="h-[34px] flex items-center gap-0.5">
        <button
          class={
            'w-[28px] h-[28px] text-[rgba(var(--text-base-rgb),0.4)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] ' +
            btnIcon
          }
          onClick={() => void appWindow.minimize()}
          title={t('nav.minimize')}
        >
          <Icon src="/icons/app-logo/minimize.svg" class="w-5 h-5" />
        </button>
        <button
          class={
            'w-[28px] h-[28px] text-[rgba(var(--text-base-rgb),0.4)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] ' +
            btnIcon
          }
          onClick={async () => {
            await appWindow.toggleMaximize();
            setIsMaximized(await appWindow.isMaximized());
          }}
          title={isMaximized() ? t('nav.restore') : t('nav.maximize')}
        >
          {isMaximized() ? (
            <Icon src="/icons/app-logo/restore.svg" class="w-5 h-5" />
          ) : (
            <Icon src="/icons/app-logo/maximize.svg" class="w-5 h-5" />
          )}
        </button>
        <button
          class={
            'w-[28px] h-[28px] text-[rgba(var(--text-base-rgb),0.4)] hover:text-[var(--on-semantic)] hover:bg-danger ' +
            btnIcon
          }
          onClick={() => void appWindow.close()}
          title={t('nav.close')}
        >
          <Icon src="/icons/app-logo/close-x.svg" class="w-5 h-5" />
        </button>
      </div>
    </div>
  );
};

export default WindowControls;

import { createSignal, onMount, Component } from 'solid-js';
import { Window } from '@tauri-apps/api/window';
import { A } from '@solidjs/router';
import { loadActivatedModels, loadAppConfig } from '../../core/api/config';
import { isLocalServerRunning, startLocalServer } from '../../core/api/engine';
import { listen } from '@tauri-apps/api/event';
import { EVENTS } from '../../core/api/events';
import Icon from './Icon';
import { btnIcon } from '../components/buttonStyles';
import {
  datas,
  setDatas,
  setSelectedModel,
  setConfig,
  ActivatedModel,
  setLocalModelStartProgress,
  isLocalModel,
  startLocalEngineForAssistant,
  currentAssistantId,
} from '../../core/store/store';
import { t } from '../../core/i18n';

/**
 * Initialize the app window instance
 */
const appWindow = new Window('main');

/**
 * Navigation bar component
 * @returns {JSX.Element} The navigation bar JSX element
 */
const NavBar: Component = () => {
  const [isMaximized, setIsMaximized] = createSignal<boolean>(false);

  /**
   * Start the local inference engine at launch (when the default/current model is local).
   */
  const startLocalModel = async (model: ActivatedModel) => {
    if (!model.local_path) return;
    const asstId = currentAssistantId() || datas.assistants[0]?.id;
    if (!asstId) {
      const isRunning = await isLocalServerRunning(model.engine_type || 'llama_cpp');
      if (!isRunning) {
        try {
          await startLocalServer({
            modelPath: model.local_path!,
            port: 8080,
            gpuLayers: 99,
            engineType: model.engine_type || 'llama_cpp',
            trustRemoteCode: false,
          });
        } catch (e) {
          console.error('Failed to auto-start the local model:', e);
        }
      }
      return;
    }
    await startLocalEngineForAssistant(model, asstId);
  };

  const handleMinimize = async () => await appWindow.minimize();
  const handleToggleMaximize = async () => {
    await appWindow.toggleMaximize();
    setIsMaximized(await appWindow.isMaximized());
  };
  const handleClose = async () => await appWindow.close();

  /**
   * On mount: load models and set up window listeners
   */
  onMount(async () => {
    const unlistenProgress = await listen(EVENTS.llamaProgress, (event) => {
      setLocalModelStartProgress((event.payload as number) * 100);
    });
    const unlistenEngineProgress = await listen(EVENTS.engineProgress, (event) => {
      setLocalModelStartProgress((event.payload as number) * 100);
    });

    // Load models and config
    try {
      const [models, config] = await Promise.all([loadActivatedModels(), loadAppConfig()]);
      setDatas('activatedModels', models);
      // Sync the app-config signal with backend truth: the store must reflect the
      // persisted config, not the localStorage mirror.
      setConfig(config);

      if (models.length > 0) {
        const lastSelectedId = config.defaultModel;
        const found = models.find((m) => m.model_id === lastSelectedId);
        const targetModel = found || models[0];
        setSelectedModel(targetModel);
        if (isLocalModel(targetModel)) {
          startLocalModel(targetModel);
        }
      }
    } catch (e) {
      console.error('Failed to initialize data:', e);
    }

    setIsMaximized(await appWindow.isMaximized());
    const unlistenResized = await appWindow.onResized(async () => {
      setIsMaximized(await appWindow.isMaximized());
    });

    return () => {
      unlistenResized();
      unlistenProgress();
      unlistenEngineProgress();
    };
  });

  return (
    <>
      <div
        data-tauri-drag-region
        class="absolute top-0 left-0 right-0 h-[60px] z-[1] [app-region:drag]"
      />

      <nav
        data-tauri-drag-region
        class="navbar relative flex justify-center items-center gap-2 px-5 h-[60px] m-0 mr-[1px] z-[100] [app-region:drag] select-none"
      >
        <div class="absolute left-[10px] top-1/2 -translate-y-1/2 flex items-center justify-center z-[1001] pointer-events-none">
          <img
            src="/icons/app-logo/logo.svg"
            alt="AIO"
            class="w-10 h-10 object-contain block [app-region:no-drag]"
          />
        </div>
        <A
          href="/chat"
          title={t('nav.chat')}
          activeClass="!text-pri font-bold"
          class="flex items-center gap-2 px-3 py-2 rounded-md transition-all duration-200 cursor-pointer text-theme-secondary hover:text-theme-primary hover:bg-white/[0.06] [app-region:no-drag]"
        >
          <Icon src="/icons/app-logo/chat.svg" class="w-6 h-6" />
        </A>

        {/* Light vertical divider between icons */}
        <span
          aria-hidden="true"
          class="w-px h-[16px] shrink-0 pointer-events-none"
          style={{ background: 'rgba(var(--text-base-rgb),0.18)' }}
        />

        <A
          href="/apps"
          title={t('nav.apps')}
          activeClass="!text-pri font-bold"
          class="flex items-center gap-2 px-3 py-2 rounded-md transition-all duration-200 cursor-pointer text-theme-secondary hover:text-theme-primary hover:bg-white/[0.06] [app-region:no-drag]"
        >
          <Icon src="/icons/app-logo/app-grid.svg" class="w-6 h-6" />
        </A>

        <A
          href="/harness"
          title={t('nav.harness')}
          activeClass="!text-pri font-bold"
          class="flex items-center gap-2 px-3 py-2 rounded-md transition-all duration-200 cursor-pointer text-theme-secondary hover:text-theme-primary hover:bg-white/[0.06] [app-region:no-drag]"
        >
          <Icon src="/icons/app-logo/terminal.svg" class="w-6 h-6" />
        </A>

        <span
          aria-hidden="true"
          class="w-px h-[16px] shrink-0 pointer-events-none"
          style={{ background: 'rgba(var(--text-base-rgb),0.18)' }}
        />

        <A
          href="/settings"
          title={t('nav.settings')}
          activeClass="!text-pri font-bold"
          class="flex items-center gap-2 px-3 py-2 rounded-md transition-all duration-200 cursor-pointer text-theme-secondary hover:text-theme-primary hover:bg-white/[0.06] [app-region:no-drag]"
        >
          <Icon src="/icons/app-logo/settings-gear.svg" class="w-6 h-6" />
        </A>

        <div class="absolute right-5 flex items-center [app-region:no-drag]">
          <button
            class={
              'w-[30px] h-[30px] ml-1 text-lg text-white/40 hover:text-white hover:bg-white/10 ' +
              btnIcon
            }
            onClick={handleMinimize}
            title={t('nav.minimize')}
          >
            <Icon src="/icons/app-logo/minimize.svg" class="w-6 h-6" />
          </button>

          <button
            class={
              'w-[30px] h-[30px] ml-1 text-lg text-white/40 hover:text-white hover:bg-white/10 ' +
              btnIcon
            }
            onClick={handleToggleMaximize}
            title={isMaximized() ? t('nav.restore') : t('nav.maximize')}
          >
            {isMaximized() ? (
              <Icon src="/icons/app-logo/restore.svg" class="w-6 h-6" />
            ) : (
              <Icon src="/icons/app-logo/maximize.svg" class="w-6 h-6" />
            )}
          </button>

          <button
            class={
              'w-[30px] h-[30px] ml-1 text-lg text-white/40 hover:text-white hover:bg-danger ' +
              btnIcon
            }
            onClick={handleClose}
            title={t('nav.close')}
          >
            <Icon src="/icons/app-logo/close-x.svg" class="w-6 h-6" />
          </button>
        </div>
      </nav>
    </>
  );
};

export default NavBar;

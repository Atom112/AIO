/**
 * @file AppBootstrap.tsx
 * @description Headless startup bootstrap (returns no UI): loads activated models and
 * app config, restores the selected model, starts a local engine when needed, and
 * forwards local-engine progress events. Extracted from the old NavBar so the shell
 * could drop the top navigation bar without losing startup behavior.
 */
import { Component, onMount } from 'solid-js';
import { listen } from '@tauri-apps/api/event';
import { loadActivatedModels, loadAppConfig } from '../../core/api/config';
import { isLocalServerRunning, startLocalServer } from '../../core/api/engine';
import { EVENTS } from '../../core/api/events';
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

/** Start the local inference engine at launch (when the selected model is local). */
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

const AppBootstrap: Component = () => {
  onMount(async () => {
    const unlistenProgress = await listen(EVENTS.llamaProgress, (event) => {
      setLocalModelStartProgress((event.payload as number) * 100);
    });
    const unlistenEngineProgress = await listen(EVENTS.engineProgress, (event) => {
      setLocalModelStartProgress((event.payload as number) * 100);
    });

    try {
      const [models, config] = await Promise.all([loadActivatedModels(), loadAppConfig()]);
      setDatas('activatedModels', models);
      // Sync the app-config signal with backend truth (not the localStorage mirror).
      setConfig(config);

      if (models.length > 0) {
        const found = models.find((m) => m.model_id === config.defaultModel);
        const targetModel = found || models[0];
        setSelectedModel(targetModel);
        if (isLocalModel(targetModel)) {
          startLocalModel(targetModel);
        }
      }
    } catch (e) {
      console.error('Failed to initialize data:', e);
    }

    return () => {
      unlistenProgress();
      unlistenEngineProgress();
    };
  });

  return null;
};

export default AppBootstrap;

import {
  Component,
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  onMount,
  onCleanup,
} from 'solid-js';
import { Portal } from 'solid-js/web';
import { useNavigate } from '@solidjs/router';
import {
  datas,
  currentAssistantId,
  setCurrentAssistantId,
  setCurrentTopicId,
  projects,
  setProjects,
  setCurrentProjectId,
  ensureProjectAssistant,
  saveSingleAssistantToBackend,
  setDatas,
  deleteAssistantFile,
  initMcpServers,
  showProjectCreateModal,
  setShowProjectCreateModal,
  openSettingsTab,
  setSettingsTabActive,
} from '../../../core/store/store';
import {
  deleteProject as deleteProjectApi,
  listProjects,
  updateProject,
} from '../../../core/api/project';
import Icon from '../../../shared/components/Icon';
import {
  menuItemDanger,
  sidebarRow,
  sidebarRowAction,
} from '../../../shared/components/buttonStyles';
import ProjectCreateModal from './ProjectCreateModal';
import TopicList from './TopicList';
import { t } from '../../../core/i18n';

interface ProjectSidebarProps {
  width: number;
  isCollapsed: boolean;
  onToggle: (e: MouseEvent) => void;
  onResize: (e: MouseEvent) => void;
  isResizing: boolean;
  onOpenSettings: (assistantId: string) => void;
  /** Layout width (px) for expanded content: when narrowing, content keeps this width and is revealed by clipping at the panel's left edge */
  revealMinPx?: number;
  /** Topic whose name is being edited (shared with the topic lists). */
  editingTopicId: string | null;
  setEditingTopicId: (id: string | null) => void;
  /** Adds a topic to the active assistant. */
  onAddTopic: () => void;
  /** Opens the export/selection flow for a topic of the active assistant. */
  onExportTopic: (topicId: string) => void;
}

/** Muted one-line placeholder for an empty topic submenu. */
const sidebarEmptyHint =
  'px-2.5 py-2 text-[0.75rem] select-none leading-relaxed text-[rgba(var(--text-base-rgb),0.3)]';

/** Larger section heading used by 话题 / 项目 (the shared label stays compact for other sidebars). */
const sidebarSectionTitle =
  'flex items-center h-7 px-2.5 text-[0.9rem] font-medium text-[rgba(var(--text-base-rgb),0.5)] select-none';

/** Round icon button used for the section "+" actions. */
const sectionAddButton =
  'flex items-center justify-center shrink-0 w-7 h-7 rounded-full bg-transparent text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors cursor-pointer';

/** Height of the draggable divider between the topics and projects panes. */
const SPLITTER_PX = 12;
/** Both panes keep at least this many pixels when the divider is dragged. */
const MIN_SPLIT_PANE_PX = 150;

const DIALOG_ASST_ID = 'default-assistant-id';

/**
 * Project sidebar: pure-chat topic list (top) + project list with agent topic
 * submenus. Selecting a top topic always continues in plain chat; project topics
 * keep the project/agent context.
 */
const ProjectSidebar: Component<ProjectSidebarProps> = (props) => {
  const navigate = useNavigate();
  const [showMenuDiv, setShowMenuDiv] = createSignal(false);
  const [isMenuAnimatingOut, setIsMenuAnimatingOut] = createSignal(false);
  const [menuState, setMenuState] = createSignal({
    isOpen: false,
    x: 0,
    y: 0,
    targetProjectId: null as string | null,
  });

  let menuCloseTimeoutId: ReturnType<typeof setTimeout>;
  const [editingProjectId, setEditingProjectId] = createSignal<string | null>(null);

  // Auto-close when clicking outside the menu (matches the topic sidebar "more" button behavior)
  onMount(() => {
    const handleClickOutside = () => {
      if (menuState().isOpen) closeMenu();
    };
    window.addEventListener('click', handleClickOutside);
    onCleanup(() => window.removeEventListener('click', handleClickOutside));

    const handleContextMenuOutside = (e: MouseEvent) => {
      if (menuState().isOpen) {
        e.preventDefault();
        closeMenu();
      }
    };
    window.addEventListener('contextmenu', handleContextMenuOutside);
    onCleanup(() => window.removeEventListener('contextmenu', handleContextMenuOutside));
  });

  /** Current assistant */
  const currentAsst = () => datas.assistants.find((a) => a.id === currentAssistantId());
  /** Currently active project ID (resolved from the assistant) */
  const activeProjectId = () => currentAsst()?.projectId ?? null;
  /** Pure-chat assistant backing the top topic list (independent of the active project). */
  const chatAssistant = () => datas.assistants.find((a) => a.id === DIALOG_ASST_ID);
  /** Assistant of a project (may be absent until the project is opened once). */
  const projectAssistant = (projectId: string) =>
    datas.assistants.find((a) => a.projectId === projectId);

  // Projects expanded into their topic submenu. The active project always expands
  // so the current context is visible after startup/project switches.
  const [expandedProjectIds, setExpandedProjectIds] = createSignal<Set<string>>(new Set());
  createEffect(() => {
    const pid = activeProjectId();
    if (!pid) return;
    setExpandedProjectIds((prev) => (prev.has(pid) ? prev : new Set(prev).add(pid)));
  });
  const toggleProjectExpanded = (projectId: string) => {
    setExpandedProjectIds((prev) => {
      const next = new Set(prev);
      if (next.has(projectId)) next.delete(projectId);
      else next.add(projectId);
      return next;
    });
  };

  // ---- Draggable divider between the 话题 and 项目 panes ----
  const [topicsRatio, setTopicsRatio] = createSignal(0.5);
  let splitAreaRef: HTMLDivElement | undefined;

  const startSplitResize = (e: MouseEvent) => {
    e.preventDefault();
    const area = splitAreaRef;
    if (!area) return;
    const rect = area.getBoundingClientRect();
    const usable = Math.max(rect.height - SPLITTER_PX, 1);
    const minRatio = Math.min(MIN_SPLIT_PANE_PX / usable, 0.5);
    const onMove = (ev: MouseEvent) => {
      const ratio = (ev.clientY - rect.top) / usable;
      setTopicsRatio(Math.min(Math.max(ratio, minRatio), 1 - minRatio));
    };
    const onUp = () => {
      document.removeEventListener('mousemove', onMove);
      document.removeEventListener('mouseup', onUp);
      document.body.style.cursor = '';
    };
    document.addEventListener('mousemove', onMove);
    document.addEventListener('mouseup', onUp);
    document.body.style.cursor = 'row-resize';
  };

  const openMenu = (e: MouseEvent, projectId: string, isRightClick = false) => {
    e.stopPropagation();
    if (isRightClick) e.preventDefault();
    if (menuState().isOpen && menuState().targetProjectId === projectId) {
      closeMenu();
      return;
    }
    setShowMenuDiv(true);
    setIsMenuAnimatingOut(false);
    let x: number, y: number;
    if (isRightClick) {
      x = e.clientX;
      y = e.clientY;
    } else {
      const rect = (e.currentTarget as Element).getBoundingClientRect();
      x = rect.left;
      y = rect.top + rect.height;
    }
    setMenuState({ isOpen: true, x, y, targetProjectId: projectId });
  };

  const closeMenu = () => {
    setMenuState((p) => ({ ...p, isOpen: false }));
    setIsMenuAnimatingOut(true);
    clearTimeout(menuCloseTimeoutId);
    menuCloseTimeoutId = setTimeout(() => {
      setShowMenuDiv(false);
      setIsMenuAnimatingOut(false);
    }, 200);
  };

  /** Switch to chat mode */
  const switchToChat = () => {
    setSettingsTabActive(false);
    setCurrentProjectId(null);
    setCurrentAssistantId(DIALOG_ASST_ID);
    const asst = datas.assistants.find((a) => a.id === DIALOG_ASST_ID);
    setCurrentTopicId(asst?.topics?.length ? asst.topics[0].id : null);
  };

  /**
   * Switch to a specific project.
   * @param preferredTopicId topic to activate after the switch; when provided it
   *   replaces the default "first topic" selection so a topic click does not
   *   transiently open an extra tab for the project's first topic.
   */
  const switchToProject = async (projectId: string, preferredTopicId?: string) => {
    setSettingsTabActive(false);
    try {
      setCurrentProjectId(projectId);
      const asstId = await ensureProjectAssistant(projectId);
      setCurrentAssistantId(asstId);
      initMcpServers(projectId);
      const asst = datas.assistants.find((a) => a.id === asstId);
      const preferred = asst?.topics.some((topic) => topic.id === preferredTopicId);
      setCurrentTopicId(
        preferred ? preferredTopicId! : asst?.topics?.length ? asst.topics[0].id : null,
      );
    } catch (e) {
      console.error('Failed to switch project:', e);
    }
  };

  /** Expand a project and make it the active context; clicking the active one toggles it. */
  const openProject = (projectId: string) => {
    if (activeProjectId() === projectId) {
      toggleProjectExpanded(projectId);
      return;
    }
    setExpandedProjectIds((prev) => (prev.has(projectId) ? prev : new Set(prev).add(projectId)));
    void switchToProject(projectId);
  };

  /**
   * Select a topic from a project submenu. Switch the project and the requested
   * topic in one step so only the clicked conversation is recorded as a tab.
   */
  const selectProjectTopic = async (projectId: string, topicId: string) => {
    setSettingsTabActive(false);
    if (activeProjectId() !== projectId) {
      await switchToProject(projectId, topicId);
      // Switching can fail (project deleted/moved); never point the active
      // assistant's topic cursor at another assistant's topic id.
      if (activeProjectId() !== projectId) return;
    }
    setCurrentTopicId(topicId);
  };

  /** Export a project submenu topic: the export flow reads the active assistant. */
  const exportProjectTopic = async (projectId: string, topicId: string) => {
    await selectProjectTopic(projectId, topicId);
    props.onExportTopic(topicId);
  };

  /** Select a topic from the top list: always pure chat (no project context). */
  const selectChatTopic = (topicId: string) => {
    setSettingsTabActive(false);
    setCurrentProjectId(null);
    setCurrentAssistantId(DIALOG_ASST_ID);
    setCurrentTopicId(topicId);
  };

  /** Create a topic in the pure-chat assistant and switch to it. */
  const addChatTopic = () => {
    setSettingsTabActive(false);
    setCurrentProjectId(null);
    setCurrentAssistantId(DIALOG_ASST_ID);
    props.onAddTopic();
  };

  /** Create a topic inside a project (agent context), used by the row + button. */
  const addProjectTopic = async (projectId: string) => {
    setSettingsTabActive(false);
    await switchToProject(projectId);
    props.onAddTopic();
  };

  /** Rename a project */
  const renameProject = async (projectId: string, newName: string) => {
    if (!newName.trim()) return;
    try {
      await updateProject(projectId, newName.trim());
      // Also update the assistant name
      const asst = datas.assistants.find((a) => a.projectId === projectId);
      if (asst) {
        setDatas('assistants', (a) => a.id === asst.id, 'name', newName.trim());
        await saveSingleAssistantToBackend(asst.id);
      }
    } catch (e) {
      alert(t('project.renameFailed') + '\n' + e);
    }
  };

  /** Delete a project */
  const deleteProject = async (projectId: string) => {
    if (!confirm(t('project.deleteConfirm'))) return;
    try {
      const asst = datas.assistants.find((a) => a.projectId === projectId);
      if (asst) {
        await deleteAssistantFile(asst.id);
        // If this assistant is currently selected, switch back to chat
        if (currentAssistantId() === asst.id) {
          switchToChat();
        }
        setDatas('assistants', (prev) => prev.filter((a) => a.id !== asst.id));
      }
      await deleteProjectApi(projectId);
      setProjects((prev) => prev.filter((p) => p.id !== projectId));
    } catch (e) {
      alert(t('project.deleteFailed') + '\n' + e);
    }
    closeMenu();
  };

  /** After a project is created */
  const handleProjectCreated = async (projectId: string) => {
    setShowProjectCreateModal(false);
    // Reload the project list
    try {
      const list = await listProjects();
      setProjects(list);
    } catch {
      /* ignore */
    }
    await switchToProject(projectId);
  };

  /** Filter: only show projects tied to project-type assistants (excludes chat and orphan assistants) */
  const projectList = createMemo(() => {
    const allProjects = projects();
    return allProjects;
  });

  /** Expansion ratio 0-1: used to interpolate padding and fade content in by width */
  const expandRatio = () => Math.min(Math.max(props.width / 15, 0), 1);
  /**
   * Expanded-content opacity: meets the rail icons' fade-out curve end to end (crossing at 4%-5%),
   * so at any width at least one of the two content layers stays visible with no empty transition frames;
   * the content itself uses a curtain-style reveal (fixed layout + clipping) and does not rely on fading to hide it.
   */
  const expandedOpacity = () => Math.min(Math.max((props.width - 4) / 1, 0), 1);
  /**
   * Curtain soft-transition mask: computes the right-edge fade zone from the exact overflow amount
   * (covering the whole clipped region plus a 20px margin) so no raw clip line is exposed: icons stay sharp
   * while labels fade out instead of being cut mid-glyph. Back at 15% width (no overflow) the fade zone
   * collapses to 0 for a seamless switch. Container width is derived from revealMin: revealMin = base*0.15 - 38 (same as ChatPage, with 2px safety margin).
   */
  const revealMask = () => {
    const w = props.width;
    if (props.isCollapsed || w >= 15) return 'none';
    const revealMin = props.revealMinPx ?? 0;
    if (revealMin <= 0) return 'none';
    const base = (revealMin + 38) / 0.15;
    const contentPx = (w / 100) * base - 2 * padX() - PAGE_SIDE_INSET_PX; // subtract the asymmetric horizontal padding
    const overflowPx = revealMin - contentPx;
    if (overflowPx <= 0.5) return 'none';
    const fadePx = Math.min(overflowPx + 20, contentPx * 0.6);
    return `linear-gradient(to right, black calc(100% - ${fadePx}px), transparent 100%)`;
  };
  /**
   * Page container left inset (ChatPage root px-[6px]). The right divider sits flush against the panel edge,
   * while left-side elements are 6px away from the window edge. Adding the same value to the right padding
   * makes the spacing to the left window edge and to the right divider equal (each state keeps its own spacing values).
   */
  const PAGE_SIDE_INSET_PX = 6;
  /** Collapsed rail width: 54px leaves 12px on each side of the icons (matching the window-edge spacing), centering icons between window edge and divider */
  const RAIL_WIDTH_PX = 54;
  /** Effective padding (px): rail value when collapsed; when expanded, interpolated from the rail value to 15px by width */
  const padY = () => (props.isCollapsed ? 6 : 6 + 9 * expandRatio());
  const padX = () => (props.isCollapsed ? 4 : 4 + 11 * expandRatio());
  /**
   * Top inset: the expanded header must sit in the same 40px band as the chat
   * tab strip (same 1px page top inset), so the logo/app icons and the tabs share
   * one horizontal center line. Collapsed keeps the rail inset.
   */
  // Keep the logo's optical top and left insets equal as the panel width animates:
  // top = 1px page + padTop + 4px inner alignment, left = 6px page + padX + 4px logo margin.
  const padTop = () => (props.isCollapsed ? 6 : padX() + 5);

  return (
    <div
      class="relative flex flex-col flex-shrink-0 min-w-0 z-10 h-full"
      style={{
        // CSS-level minimum width: whatever width the upper layer computes, the panel physically cannot be narrower than the collapsed rail
        'min-width': `${RAIL_WIDTH_PX}px`,
        // Curtain-reveal layout width (child content lays out at this width; narrowing clips it instead of reflowing)
        '--reveal-min': `${props.revealMinPx ?? 0}px`,
        width: props.isCollapsed ? `${RAIL_WIDTH_PX}px` : `${props.width}%`,
        // Right padding exceeds the left by PAGE_SIDE_INSET_PX to compensate the page container's left inset,
        // equalizing spacing to the left window edge and the right divider (interpolated by width; each state takes its own value)
        padding: `${padTop()}px ${padX() + PAGE_SIDE_INSET_PX}px ${padY()}px ${padX()}px`,
        transition: props.isResizing ? 'none' : 'all 0.3s cubic-bezier(0.4, 0, 0.2, 1)',
      }}
      onContextMenu={(e) => e.preventDefault()}
    >
      <div class="relative flex-1 min-h-0">
        {/* Expanded state - curtain-style soft reveal: content keeps its full layout without reflow, the part beyond the panel is clipped, and the right edge uses a mask fade instead of a hard clip */}
        <div
          class="absolute inset-0 overflow-hidden transition-opacity ease-out"
          style={{
            opacity: props.isCollapsed ? 0 : expandedOpacity(),
            'pointer-events': props.isCollapsed || expandedOpacity() < 0.5 ? 'none' : 'auto',
            'mask-image': revealMask(),
            transition: props.isResizing ? 'none' : 'opacity 0.3s ease-out',
          }}
        >
          <div
            class="h-full w-full flex flex-col overflow-hidden"
            style={{ 'min-width': 'var(--reveal-min, 0px)' }}
          >
            {/* Sidebar header: brand + app-section entries. Mirrors the tab strip's
                40px/34px row so icons and tab labels share one horizontal centre line. */}
            <div class="h-10 shrink-0 flex items-end mb-2 [app-region:drag]">
              <div class="h-9 w-full flex items-center gap-1">
                <img
                  src="/icons/app-logo/logo.svg"
                  alt="AIO"
                  class="w-9 h-9 ml-1 object-contain block [app-region:no-drag]"
                />
                <div class="flex-1 h-full [app-region:drag]" />
                <button
                  type="button"
                  class="flex items-center justify-center w-8 h-8 rounded-md text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors [app-region:no-drag]"
                  title={t('nav.apps')}
                  onClick={() => navigate('/apps')}
                >
                  <Icon src="/icons/app-logo/app-grid.svg" class="w-5 h-5" />
                </button>
                <button
                  type="button"
                  class="flex items-center justify-center w-8 h-8 rounded-md text-[rgba(var(--text-base-rgb),0.45)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors [app-region:no-drag]"
                  title={t('nav.harness')}
                  onClick={() => navigate('/harness')}
                >
                  <Icon src="/icons/app-logo/terminal.svg" class="w-5 h-5" />
                </button>
              </div>
            </div>

            <div ref={splitAreaRef} class="flex-1 flex flex-col min-h-0 overflow-hidden">
              {/* Pure-chat topics: always the default assistant. Selecting one leaves
                any project/agent context and continues in plain chat mode. */}
              <div
                class="flex flex-col shrink-0 min-h-0"
                style={{
                  height: `calc(${topicsRatio() * 100}% - ${topicsRatio() * SPLITTER_PX}px)`,
                  'min-height': `${MIN_SPLIT_PANE_PX}px`,
                }}
              >
                <div class="flex items-center gap-2 shrink-0 pr-1">
                  <div class={sidebarSectionTitle + ' flex-1'}>{t('chat.sidebar.topics')}</div>
                  <button
                    type="button"
                    class={sectionAddButton}
                    title={t('chat.newTopic')}
                    aria-label={t('chat.newTopic')}
                    onClick={addChatTopic}
                  >
                    <Icon name="plus" size={14} stroke-width={2.6} />
                  </button>
                </div>
                <div class="flex-1 min-h-0 overflow-y-auto mt-2">
                  <Show
                    when={chatAssistant()}
                    fallback={<div class={sidebarEmptyHint}>{t('chat.sidebar.noTopics')}</div>}
                  >
                    {(asst) => (
                      <TopicList
                        assistant={asst()}
                        editingTopicId={props.editingTopicId}
                        setEditingTopicId={props.setEditingTopicId}
                        onExportTopic={(topicId) => {
                          // The export flow reads the active assistant; the top list is
                          // always plain chat, so enter chat context before exporting.
                          selectChatTopic(topicId);
                          props.onExportTopic(topicId);
                        }}
                        onSelectTopic={(_assistantId, topicId) => selectChatTopic(topicId)}
                        showSearch
                        showCollab
                      />
                    )}
                  </Show>
                </div>
              </div>

              {/* Draggable divider: topics above, projects below; both keep a minimum height. */}
              <div
                class="group h-3 shrink-0 flex items-center cursor-row-resize select-none"
                onMouseDown={startSplitResize}
              >
                <div class="w-full border-t border-[rgba(var(--border-rgb),0.1)] group-hover:border-[rgba(var(--border-rgb),0.25)]" />
              </div>

              {/* Project section: each project expands into its topic submenu */}
              <div
                class="flex flex-col flex-1 min-h-0"
                style={{ 'min-height': `${MIN_SPLIT_PANE_PX}px` }}
              >
                <div class="flex items-center gap-2 shrink-0 pr-1">
                  <div class={sidebarSectionTitle + ' flex-1'}>{t('project.sidebar.project')}</div>
                  <button
                    type="button"
                    class={sectionAddButton}
                    title={t('project.sidebar.newProject')}
                    aria-label={t('project.sidebar.newProject')}
                    onClick={() => setShowProjectCreateModal(true)}
                  >
                    <Icon name="plus" size={14} stroke-width={2.6} />
                  </button>
                </div>
                <div class="flex-1 min-h-0 overflow-y-auto mt-2">
                  <For each={projectList()}>
                    {(project) => {
                      const isExpanded = () => expandedProjectIds().has(project.id);
                      return (
                        <>
                          <div
                            class={sidebarRow + ' my-0.5'}
                            classList={{
                              'active-glow text-[rgb(var(--text-base-rgb))]':
                                activeProjectId() === project.id,
                            }}
                            onContextMenu={(e) => openMenu(e as MouseEvent, project.id, true)}
                            onClick={() => openProject(project.id)}
                          >
                            <button
                              type="button"
                              class="flex items-center justify-center shrink-0 w-5 h-5 -ml-1 rounded-md border-none bg-transparent cursor-pointer text-[rgba(var(--text-base-rgb),0.4)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150"
                              title={
                                isExpanded()
                                  ? t('project.sidebar.collapseProject')
                                  : t('project.sidebar.expandProject')
                              }
                              aria-expanded={isExpanded()}
                              onClick={(e) => {
                                e.stopPropagation();
                                toggleProjectExpanded(project.id);
                              }}
                            >
                              <Icon
                                name="caret-down"
                                size={12}
                                class={
                                  'transition-transform duration-200 ' +
                                  (isExpanded() ? '' : '-rotate-90')
                                }
                              />
                            </button>
                            <Show
                              when={editingProjectId() === project.id}
                              fallback={
                                <>
                                  <Icon name="folder" size={15} class="shrink-0" />
                                  <span class="flex-1 min-w-0 truncate">{project.name}</span>
                                </>
                              }
                            >
                              <input
                                class="flex-grow rounded-md px-2 py-1 text-[0.85rem] h-7 outline-none w-full"
                                style={{
                                  background: 'rgba(var(--overlay-rgb),0.06)',
                                  border: '1px solid var(--border-dim)',
                                  color: 'rgba(var(--text-base-rgb),0.85)',
                                }}
                                value={project.name}
                                ref={(el) => {
                                  setTimeout(() => {
                                    el.focus();
                                    el.select();
                                  }, 0);
                                }}
                                onBlur={(e) => {
                                  renameProject(project.id, e.currentTarget.value);
                                  setEditingProjectId(null);
                                }}
                                onKeyDown={(e) => {
                                  if (e.key === 'Enter') {
                                    renameProject(project.id, e.currentTarget.value);
                                    setEditingProjectId(null);
                                  } else if (e.key === 'Escape') setEditingProjectId(null);
                                }}
                                onClick={(e) => e.stopPropagation()}
                              />
                            </Show>

                            <button
                              class={sidebarRowAction}
                              onClick={(e) => {
                                e.stopPropagation();
                                void addProjectTopic(project.id);
                              }}
                              title={t('chat.newTopic')}
                              aria-label={t('chat.newTopic')}
                            >
                              <Icon name="plus" size={12} stroke-width={2.6} />
                            </button>
                            <button
                              class={sidebarRowAction}
                              onClick={(e) => openMenu(e as MouseEvent, project.id)}
                              title={t('common.more')}
                            >
                              <Icon src="/icons/app-logo/dot-menu.svg" class="w-4 h-4" />
                            </button>
                          </div>

                          {/* Keep the submenu mounted and animate its row track so
                              expanding/collapsing does not jump the list. */}
                          <div
                            class="grid transition-[grid-template-rows,opacity] duration-200 ease-out"
                            style={{
                              'grid-template-rows': isExpanded() ? '1fr' : '0fr',
                              opacity: isExpanded() ? '1' : '0',
                            }}
                            inert={!isExpanded()}
                          >
                            <div class="overflow-hidden min-h-0">
                              <div
                                class="ml-3 pl-1.5 border-l"
                                style={{ 'border-color': 'var(--border-dim)' }}
                              >
                                <Show
                                  when={projectAssistant(project.id)}
                                  fallback={
                                    <div class={sidebarEmptyHint}>{t('chat.sidebar.noTopics')}</div>
                                  }
                                >
                                  {(asst) => (
                                    <TopicList
                                      assistant={asst()}
                                      editingTopicId={props.editingTopicId}
                                      setEditingTopicId={props.setEditingTopicId}
                                      onExportTopic={(topicId) =>
                                        void exportProjectTopic(project.id, topicId)
                                      }
                                      onSelectTopic={(_assistantId, topicId) =>
                                        void selectProjectTopic(project.id, topicId)
                                      }
                                      compact
                                    />
                                  )}
                                </Show>
                              </div>
                            </div>
                          </div>
                        </>
                      );
                    }}
                  </For>
                </div>
              </div>
            </div>

            {/* Settings entry: bottom-left corner of the sidebar */}
            <div
              class="shrink-0 mt-1 pt-2 border-t"
              style={{ 'border-color': 'var(--border-dim)' }}
            >
              <div class={sidebarRow + ' my-0.5'} onClick={() => openSettingsTab()}>
                <Icon src="/icons/app-logo/settings-gear.svg" class="w-4 h-4 shrink-0" />
                <span class="flex-1 min-w-0 truncate">{t('nav.settings')}</span>
              </div>
            </div>
          </div>
        </div>
      </div>

      {/* Collapsed state (icon rail) - attached to the panel root with right inset PAGE_SIDE_INSET_PX: icons center in the window-edge-to-divider band with equal spacing on both sides; fades to zero with opacity when expanded, so the right inset has no visual effect */}
      <div
        class="absolute ease-out"
        style={{
          inset: `0 ${PAGE_SIDE_INSET_PX}px 0 0`,
          opacity: props.isCollapsed ? 1 : Math.min(Math.max((4 - props.width) / 1, 0), 1),
          'pointer-events': props.isCollapsed ? 'auto' : 'none',
          transition: props.isResizing ? 'none' : 'opacity 0.3s ease-out',
        }}
      >
        <div class="flex flex-col items-center gap-3 py-2 h-full">
          <div class="h-10 shrink-0 w-full flex items-center justify-center">
            <img src="/icons/app-logo/logo.svg" alt="AIO" class="w-9 h-9 object-contain block" />
          </div>
          <div class="flex-1 w-full" />
          <button
            class="flex items-center justify-center w-8 h-8 rounded-lg transition-colors duration-150 text-[rgba(var(--text-base-rgb),0.5)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]"
            onClick={() => navigate('/apps')}
            title={t('nav.apps') as string}
          >
            <Icon src="/icons/app-logo/app-grid.svg" class="w-5 h-5" />
          </button>
          <button
            class="flex items-center justify-center w-8 h-8 rounded-lg transition-colors duration-150 text-[rgba(var(--text-base-rgb),0.5)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]"
            onClick={() => navigate('/harness')}
            title={t('nav.harness') as string}
          >
            <Icon src="/icons/app-logo/terminal.svg" class="w-5 h-5" />
          </button>
          <button
            class="flex items-center justify-center w-8 h-8 rounded-lg transition-colors duration-150 text-[rgba(var(--text-base-rgb),0.5)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]"
            onClick={() => openSettingsTab()}
            title={t('nav.settings') as string}
          >
            <Icon src="/icons/app-logo/settings-gear.svg" class="w-5 h-5" />
          </button>
        </div>
      </div>

      {/* Context menu */}
      {showMenuDiv() && (
        <Portal>
          <div
            class="menu-surface fixed z-[1500] min-w-[150px] p-1 origin-top-left"
            style={{
              top: `${menuState().y}px`,
              left: `${menuState().x}px`,
              background: 'var(--acrylic-bg)',
              'backdrop-filter': 'blur(24px) saturate(150%)',
              border: '1px solid var(--acrylic-border)',
              animation: isMenuAnimatingOut()
                ? 'contextMenuOut 0.14s ease-in forwards'
                : 'contextMenuIn 0.18s cubic-bezier(0.2, 0.8, 0.2, 1) forwards',
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <button
              class="w-full text-left px-3 py-2 bg-transparent border-none cursor-pointer rounded-lg transition-all duration-200 text-[rgba(var(--text-base-rgb),0.75)] hover:bg-pri-10 hover:text-[rgb(var(--text-base-rgb))]"
              onClick={() => {
                const pid = menuState().targetProjectId;
                if (pid) {
                  const asst = datas.assistants.find((a) => a.projectId === pid);
                  if (asst) props.onOpenSettings(asst.id);
                }
                closeMenu();
              }}
            >
              {t('project.settings')}
            </button>
            <button
              class="w-full text-left px-3 py-2 bg-transparent border-none cursor-pointer rounded-lg transition-all duration-200 text-[rgba(var(--text-base-rgb),0.75)] hover:bg-pri-10 hover:text-[rgb(var(--text-base-rgb))]"
              onClick={() => {
                const pid = menuState().targetProjectId;
                if (pid) setEditingProjectId(pid);
                closeMenu();
              }}
            >
              {t('project.rename')}
            </button>
            <button
              class={menuItemDanger}
              onClick={() => deleteProject(menuState().targetProjectId!)}
            >
              {t('project.delete')}
            </button>
          </div>
        </Portal>
      )}

      {/* New project modal - portaled to body to avoid clipping by the sidebar's overflow-hidden */}
      <Show when={showProjectCreateModal()}>
        <Portal>
          <ProjectCreateModal
            onClose={() => setShowProjectCreateModal(false)}
            onCreated={handleProjectCreated}
          />
        </Portal>
      </Show>

      {/* Three-pane divider line: placed on the panel edge (+/-0.5px), its center exactly aligned with the resize handle below */}
      <span
        aria-hidden="true"
        class="absolute top-[41px] bottom-0 w-px pointer-events-none"
        style={{ right: '-0.5px', background: 'rgba(var(--text-base-rgb),0.07)' }}
      />

      {/* Resize handle: 6px grab strip centered on the panel edge (concentric with the divider line); when collapsed it can still be dragged outward to expand */}
      <div
        class="absolute top-0 bottom-0 right-[-3px] w-[6px] flex items-center justify-center cursor-ew-resize z-[1000] group"
        onMouseDown={(e) => props.onResize(e as MouseEvent)}
      >
        <div
          class="absolute z-[1001] w-[10px] h-12 rounded-[20px] backdrop-blur-md cursor-pointer flex items-center justify-center text-xs font-bold transition-all duration-200 opacity-0 group-hover:opacity-100 hover:scale-110"
          style={{
            background: 'rgba(var(--text-base-rgb),0.08)',
            color: 'rgba(var(--text-base-rgb),0.6)',
            'box-shadow': '0 2px 8px rgba(0,0,0,0.3)',
          }}
          title={props.isCollapsed ? t('project.sidebar.expand') : t('project.sidebar.collapse')}
          onClick={(e) => {
            e.stopPropagation();
            props.onToggle(e);
          }}
        >
          <Icon name={props.isCollapsed ? 'chevron-right' : 'chevron-left'} size={10} />
        </div>
      </div>
    </div>
  );
};

export default ProjectSidebar;

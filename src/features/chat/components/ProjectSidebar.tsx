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
import {
  datas,
  currentAssistantId,
  currentTopicId,
  setCurrentAssistantId,
  setCurrentTopicId,
  projects,
  setProjects,
  setCurrentProjectId,
  ensureProjectAssistant,
  exitSubagentView,
  setDatas,
  deleteAssistantFile,
  initMcpServers,
  showProjectCreateModal,
  setShowProjectCreateModal,
  openSettingsTab,
  setSettingsTabActive,
  setPendingSearchJump,
} from '../../../core/store/store';
import { deleteProject as deleteProjectApi, listProjects } from '../../../core/api/project';
import Icon from '../../../shared/components/Icon';
import {
  menuItem,
  menuItemDanger,
  sidebarRow,
  sidebarRowAction,
} from '../../../shared/components/buttonStyles';
import {
  loadTopicDrawerExpanded,
  loadTopicDrawerHeight,
  saveTopicDrawerExpanded,
  saveTopicDrawerHeight,
  TOPIC_DRAWER_MIN_PX,
} from '../../../core/store/layout';
import ProjectCreateModal from './ProjectCreateModal';
import TopicList from './TopicList';
import TopicSearchModal from './TopicSearchModal';
import {
  SidebarBrandHeader,
  SidebarBrandLogo,
  WorkbenchModeMenu,
} from '../../../shared/components/SidebarChrome';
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
  /** Narrowest settled expanded width as a percentage of the page width (fixed 230px floor at the current window size). */
  minWidthPct?: number;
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
  'px-2.5 py-2 text-[0.75rem] select-none leading-relaxed text-[rgba(var(--text-base-rgb),0.4)]';

/** Section heading used by the projects pane; the topics drawer uses the same compact size. */
const sidebarSectionTitle =
  'flex items-center h-7 px-2.5 text-[0.7rem] font-medium text-[rgba(var(--text-base-rgb),0.6)] select-none';

/** Round icon button used for the section "+" actions. */
const sectionAddButton =
  'flex items-center justify-center shrink-0 w-7 h-7 rounded-full bg-transparent text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)] transition-colors cursor-pointer';

/** The drawer may grow up to this fraction of the space above the footer. */
const DRAWER_MAX_RATIO = 0.6;

/** Rounded-square icon button used for sidebar header actions. */
const footerIconButton =
  'flex items-center justify-center shrink-0 w-9 h-9 rounded-lg border-none bg-transparent cursor-pointer transition-colors duration-150 text-[rgba(var(--text-base-rgb),0.6)] hover:text-[rgb(var(--text-base-rgb))] hover:bg-[var(--hover-bg)]';

/** Expanded horizontal padding (px); reduced from the legacy 15px so sidebar content sits closer to both edges. */
const EXPANDED_PAD_X = 6;
/** Page container left inset (ChatPage root px-[6px]); the panel adds the same value to its right padding so both sides match. */
const PAGE_SIDE_INSET_PX = 6;
/** Content-box inset of the minimal expanded panel: both horizontal paddings plus a 2px reveal safety margin. */
export const PROJECT_SIDEBAR_REVEAL_INSET_PX = 2 * EXPANDED_PAD_X + PAGE_SIDE_INSET_PX + 2;

const DIALOG_ASST_ID = 'default-assistant-id';

/**
 * Project sidebar: pure-chat topic list (top) + project list with agent topic
 * submenus. Selecting a top topic always continues in plain chat; project topics
 * keep the project/agent context.
 */
const ProjectSidebar: Component<ProjectSidebarProps> = (props) => {
  const [showMenuDiv, setShowMenuDiv] = createSignal(false);
  const [isMenuAnimatingOut, setIsMenuAnimatingOut] = createSignal(false);
  const [menuState, setMenuState] = createSignal({
    isOpen: false,
    x: 0,
    y: 0,
    targetProjectId: null as string | null,
  });

  let menuCloseTimeoutId: ReturnType<typeof setTimeout>;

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
  /** Search scope: the plain chat assistant plus every project assistant. */
  const searchAssistants = createMemo(() =>
    datas.assistants.filter((a) => a.id === DIALOG_ASST_ID || a.projectId),
  );
  /** Project label for a search result owned by a project assistant. */
  const projectNameFor = (assistantId: string) => {
    const asst = datas.assistants.find((a) => a.id === assistantId);
    if (!asst?.projectId) return undefined;
    return projects().find((p) => p.id === asst.projectId)?.name;
  };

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

  // ---- Collapsible topics drawer (pure-chat topics below the projects) ----
  const [drawerExpanded, setDrawerExpanded] = createSignal(loadTopicDrawerExpanded());
  const [drawerHeight, setDrawerHeight] = createSignal(loadTopicDrawerHeight());
  const [isResizingDrawer, setIsResizingDrawer] = createSignal(false);
  const [topicSearchOpen, setTopicSearchOpen] = createSignal(false);
  let drawerHostRef: HTMLDivElement | undefined;

  const toggleTopicDrawer = () => {
    const next = !drawerExpanded();
    setDrawerExpanded(next);
    saveTopicDrawerExpanded(next);
  };

  const startDrawerResize = (e: MouseEvent) => {
    e.preventDefault();
    if (!drawerExpanded()) return;
    const host = drawerHostRef;
    if (!host) return;
    const startY = e.clientY;
    const startH = drawerHeight();
    setIsResizingDrawer(true);
    const onMove = (ev: MouseEvent) => {
      const maxH = Math.max(TOPIC_DRAWER_MIN_PX, Math.floor(host.clientHeight * DRAWER_MAX_RATIO));
      const next = Math.min(maxH, Math.max(TOPIC_DRAWER_MIN_PX, startH + (startY - ev.clientY)));
      setDrawerHeight(next);
    };
    const onUp = () => {
      document.removeEventListener('mousemove', onMove);
      document.removeEventListener('mouseup', onUp);
      document.body.style.cursor = '';
      setIsResizingDrawer(false);
      saveTopicDrawerHeight(drawerHeight());
    };
    document.addEventListener('mousemove', onMove);
    document.addEventListener('mouseup', onUp);
    document.body.style.cursor = 'ns-resize';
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
    exitSubagentView();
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
    exitSubagentView();
    setCurrentProjectId(null);
    setCurrentAssistantId(DIALOG_ASST_ID);
    setCurrentTopicId(topicId);
  };

  /** Open a conversation from the search dialog; project assistants switch project first. */
  const openSearchTopic = async (assistantId: string, topicId: string, messageId?: string) => {
    setTopicSearchOpen(false);
    const asst = datas.assistants.find((a) => a.id === assistantId);
    if (asst?.projectId) {
      await selectProjectTopic(asst.projectId, topicId);
    } else {
      selectChatTopic(topicId);
    }
    if (messageId && currentTopicId() === topicId) {
      setPendingSearchJump({ topicId, messageId });
    }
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

  /** Narrowest settled expanded width (%): defaults to the legacy 15% when no live floor is supplied. */
  const minWidthPct = () => props.minWidthPct ?? 15;
  /** Expansion ratio 0-1: used to interpolate padding and fade content in by width */
  const expandRatio = () => Math.min(Math.max(props.width / minWidthPct(), 0), 1);
  /**
   * Expanded-content opacity: meets the rail icons' fade-out curve end to end (crossing at 4%-5%),
   * so at any width at least one of the two content layers stays visible with no empty transition frames;
   * the content itself uses a curtain-style reveal (fixed layout + clipping) and does not rely on fading to hide it.
   */
  const expandedOpacity = () => Math.min(Math.max((props.width - 4) / 1, 0), 1);
  /**
   * Curtain soft-transition mask: computes the right-edge fade zone from the exact overflow amount
   * (covering the whole clipped region plus a 20px margin) so no raw clip line is exposed: icons stay sharp
   * while labels fade out instead of being cut mid-glyph. Back at the minimal width (no overflow) the fade zone
   * collapses to 0 for a seamless switch. Container width is derived from revealMin: revealMin = minWidth - PROJECT_SIDEBAR_REVEAL_INSET_PX (ChatPage uses the same inset).
   */
  const revealMask = () => {
    const w = props.width;
    if (props.isCollapsed) return 'none';
    const revealMin = props.revealMinPx ?? 0;
    if (revealMin <= 0) return 'none';
    const base = (revealMin + PROJECT_SIDEBAR_REVEAL_INSET_PX) / (minWidthPct() / 100);
    const contentPx = (w / 100) * base - 2 * padX() - PAGE_SIDE_INSET_PX; // subtract the asymmetric horizontal padding
    const overflowPx = revealMin - contentPx;
    if (overflowPx <= 0.5) return 'none';
    const fadePx = Math.min(overflowPx + 20, contentPx * 0.6);
    return `linear-gradient(to right, black calc(100% - ${fadePx}px), transparent 100%)`;
  };
  /** Collapsed rail width: 54px leaves 12px on each side of the icons (matching the window-edge spacing), centering icons between window edge and panel edge */
  const RAIL_WIDTH_PX = 54;
  /** Effective bottom padding (px): matches the 12px visual left/top/bottom inset (page pb 6 + settings row margin 2). */
  const padY = () => (props.isCollapsed ? 6 : 6 - 2 * expandRatio());
  /** Effective horizontal padding (px): rail value when collapsed; expanded interpolates up to EXPANDED_PAD_X. */
  const padX = () => (props.isCollapsed ? 4 : 4 + (EXPANDED_PAD_X - 4) * expandRatio());
  /**
   * Top inset: places the brand row's visual top inset at 12px, matching the 12px
   * visual left inset (page 6 + padX 6); the header stays vertically aligned with
   * the logo and independent of the horizontal padding.
   */
  const padTop = () => (props.isCollapsed ? 6 : 6 + expandRatio());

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
        // equalizing spacing to the left window edge and the panel edge (interpolated by width; each state takes its own value)
        padding: `${padTop()}px ${padX() + PAGE_SIDE_INSET_PX}px ${padY()}px ${padX()}px`,
        '--sidebar-brand-pad-left': `${padX()}px`,
        transition: props.isResizing ? 'none' : 'all 0.3s cubic-bezier(0.4, 0, 0.2, 1)',
      }}
      onContextMenu={(e) => e.preventDefault()}
    >
      <Show when={props.isCollapsed}>
        <SidebarBrandLogo topPx={11} />
      </Show>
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
            <SidebarBrandHeader
              section="chat"
              actions={
                <>
                  <button
                    type="button"
                    class={footerIconButton}
                    title={t('nav.settings')}
                    aria-label={t('nav.settings') as string}
                    onClick={() => openSettingsTab()}
                  >
                    <Icon src="/icons/app-logo/settings-gear.svg" class="w-[18px] h-[18px]" />
                  </button>
                  <button
                    type="button"
                    class={footerIconButton}
                    title={t('chat.searchHistory')}
                    aria-label={t('chat.searchHistory') as string}
                    onClick={() => setTopicSearchOpen(true)}
                  >
                    <Icon name="search" size={17} />
                  </button>
                </>
              }
            />

            <div ref={drawerHostRef} class="flex-1 flex flex-col min-h-0 overflow-hidden">
              {/* Projects (workspaces) take the flexible upper area; each project
                  expands into its topic submenu. Pure-chat topics live in the
                  collapsible drawer below. */}
              <div
                class="flex flex-col flex-1 min-h-0 mt-1 pt-3 border-t"
                style={{ 'border-color': 'var(--border-dim)' }}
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
                <div class="flex-1 min-h-0 overflow-y-auto mt-0.5">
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
                              class="flex items-center justify-center shrink-0 w-5 h-5 -ml-1 rounded-md border-none bg-transparent cursor-pointer text-[rgba(var(--text-base-rgb),0.5)] hover:text-[rgba(var(--text-base-rgb),0.85)] hover:bg-[var(--hover-bg)] transition-colors duration-150"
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
                            <Icon name="folder" size={15} class="shrink-0 -ml-1" />
                            <span class="flex-1 min-w-0 truncate -ml-1">{project.name}</span>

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
                              class={sidebarRowAction + ' -ml-1 -mr-1'}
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
                                class="ml-3 pl-1.5 pb-2 border-l"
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

              {/* Collapsible topics drawer: pure-chat topics of the default assistant.
                  The header toggles open/closed; the grip above it resizes the body.
                  Selecting a topic leaves any project context and continues in plain chat. */}
              <div
                class="shrink-0 flex flex-col border-t"
                style={{ 'border-color': 'var(--border-dim)' }}
              >
                <Show when={drawerExpanded()}>
                  <div
                    class="h-2 w-full cursor-ns-resize flex items-center justify-center group hover:bg-[var(--hover-bg)] transition-colors"
                    title={t('chat.sidebar.resizeTopicsDrawer')}
                    onMouseDown={startDrawerResize}
                  >
                    <div class="w-9 h-1 rounded-full bg-[rgba(var(--text-base-rgb),0.18)] group-hover:bg-[rgba(var(--primary-rgb),0.55)] transition-colors" />
                  </div>
                </Show>
                <div class="px-2 py-1.5 flex items-center justify-between gap-2 select-none">
                  <span class="text-[0.7rem] font-medium text-[rgba(var(--text-base-rgb),0.6)] truncate">
                    {t('chat.sidebar.topics')}
                  </span>
                  <div class="flex items-center gap-0.5 shrink-0">
                    <button
                      type="button"
                      class={sectionAddButton}
                      title={t('chat.newTopic')}
                      aria-label={t('chat.newTopic')}
                      onClick={(e) => {
                        e.stopPropagation();
                        addChatTopic();
                      }}
                    >
                      <Icon name="plus" size={14} stroke-width={2.6} />
                    </button>
                    <button
                      type="button"
                      class={sectionAddButton}
                      title={
                        drawerExpanded()
                          ? t('chat.sidebar.collapseTopicsDrawer')
                          : t('chat.sidebar.expandTopicsDrawer')
                      }
                      aria-label={
                        drawerExpanded()
                          ? t('chat.sidebar.collapseTopicsDrawer')
                          : t('chat.sidebar.expandTopicsDrawer')
                      }
                      aria-expanded={drawerExpanded()}
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleTopicDrawer();
                      }}
                    >
                      <span
                        class="inline-flex items-center justify-center transition-transform duration-200"
                        classList={{ 'rotate-180': drawerExpanded() }}
                      >
                        <Icon name="chevron-up" size={15} />
                      </span>
                    </button>
                  </div>
                </div>
                <div
                  class="overflow-hidden"
                  style={{
                    height: drawerExpanded() ? `${drawerHeight()}px` : '0px',
                    opacity: drawerExpanded() ? '1' : '0',
                    transition: isResizingDrawer()
                      ? 'none'
                      : 'height 0.28s cubic-bezier(0.22, 1, 0.36, 1), opacity 0.22s ease',
                  }}
                  inert={!drawerExpanded()}
                >
                  <div class="h-full overflow-y-auto px-0.5 pb-3">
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
                            // The export flow reads the active assistant; this list is
                            // always plain chat, so enter chat context before exporting.
                            selectChatTopic(topicId);
                            props.onExportTopic(topicId);
                          }}
                          onSelectTopic={(_assistantId, topicId) => selectChatTopic(topicId)}
                          showCollab
                        />
                      )}
                    </Show>
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>

      {/* Collapsed state (icon rail) - attached to the panel root with right inset PAGE_SIDE_INSET_PX: icons center in the window-edge-to-panel-edge band with equal spacing on both sides; fades to zero with opacity when expanded, so the right inset has no visual effect */}
      <div
        class="absolute ease-out"
        style={{
          inset: `0 ${PAGE_SIDE_INSET_PX}px 0 0`,
          opacity: props.isCollapsed ? 1 : Math.min(Math.max((4 - props.width) / 1, 0), 1),
          'pointer-events': props.isCollapsed ? 'auto' : 'none',
          transition: props.isResizing ? 'none' : 'opacity 0.3s ease-out',
        }}
      >
        <div class="flex flex-col items-center gap-3 pt-[59px] pb-2 h-full">
          <WorkbenchModeMenu section="chat" inRail />
          <div class="flex-1 w-full" />
          <button
            class="flex items-center justify-center w-8 h-8 rounded-lg transition-colors duration-150 text-[rgba(var(--text-base-rgb),0.6)] hover:bg-[var(--hover-bg)] hover:text-[rgb(var(--text-base-rgb))]"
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
              class={menuItem}
              onClick={() => {
                const pid = menuState().targetProjectId;
                if (pid) {
                  const asst = datas.assistants.find((a) => a.projectId === pid);
                  if (asst) props.onOpenSettings(asst.id);
                }
                closeMenu();
              }}
            >
              <Icon name="gear" size={14} class="shrink-0" />
              {t('project.settings')}
            </button>
            <button
              class={menuItemDanger}
              onClick={() => deleteProject(menuState().targetProjectId!)}
            >
              <Icon name="trash" size={14} class="shrink-0" />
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

      {/* Chat history search dialog: opened from the footer search button */}
      <Show when={topicSearchOpen()}>
        <TopicSearchModal
          assistants={searchAssistants()}
          projectNameFor={projectNameFor}
          onClose={() => setTopicSearchOpen(false)}
          onSelectTopic={(assistantId, topicId) => void openSearchTopic(assistantId, topicId)}
          onSelectMatch={(m) => void openSearchTopic(m.assistantId, m.topicId, m.messageId)}
        />
      </Show>

      {/* Resize handle: 6px grab strip centered on the panel edge; when collapsed it can still be dragged outward to expand */}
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

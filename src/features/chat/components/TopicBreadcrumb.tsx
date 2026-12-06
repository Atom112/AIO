/**
 * Conversation breadcrumb (shadcn-style): project > topic > branch topic > subagent.
 *
 * Every ancestor crumb navigates by switching the active project/assistant/topic;
 * the tab strip records the conversation when it becomes active, so an unopened
 * topic gets a new tab and already-open tabs stay untouched. The last crumb is the
 * current page and renders as plain text.
 */
import { Component, For, Show, createMemo } from 'solid-js';
import Icon from '../../../shared/components/Icon';
import { t } from '../../../core/i18n';
import {
  activeSubagentView,
  currentAssistantId,
  datas,
  findSubagentStep,
  projects,
  setActiveSubagentView,
  type Topic,
} from '../../../core/store/store';
import { subagentProfileLabel } from '../../../core/utils/subagentProfileStyle';
import { buildTopicChain } from '../../../core/utils/topicTree';
import { switchToProject, switchToTopic } from '../utils/topicActions';

interface Crumb {
  key: string;
  label: string;
  current: boolean;
  onClick?: () => void;
}

interface TopicBreadcrumbProps {
  topic: Topic | null;
  /** Layout classes for the nav (headers pass flex sizing). */
  class?: string;
}

const TopicBreadcrumb: Component<TopicBreadcrumbProps> = (props) => {
  const assistant = createMemo(() => datas.assistants.find((a) => a.id === currentAssistantId()));

  const project = createMemo(() => {
    const id = assistant()?.projectId;
    return id ? projects().find((p) => p.id === id) : undefined;
  });

  /** Root-first ancestor chain (parentTopicId), cycle-safe for corrupt data. */
  const topicChain = createMemo<Topic[]>(() => {
    const topic = props.topic;
    if (!topic) return [];
    return buildTopicChain(assistant()?.topics ?? [], topic);
  });

  const subagent = createMemo(() =>
    activeSubagentView()
      ? findSubagentStep(props.topic, activeSubagentView()?.subagentId)
      : undefined,
  );

  const crumbs = createMemo<Crumb[]>(() => {
    const out: Omit<Crumb, 'current'>[] = [];
    const proj = project();
    const asst = assistant();
    if (proj) {
      out.push({
        key: `project:${proj.id}`,
        label: proj.name,
        onClick: () => {
          // switchToProject clears subagent tabs (ids are topic-scoped)
          void switchToProject(proj.id);
        },
      });
    }
    for (const tp of topicChain()) {
      out.push({
        key: `topic:${tp.id}`,
        label: tp.name,
        onClick: asst
          ? () => {
              void switchToTopic(asst.id, proj?.id ?? null, tp.id);
            }
          : activeSubagentView()
            ? () => setActiveSubagentView(null)
            : undefined,
      });
    }
    const sub = subagent();
    if (sub) {
      out.push({
        key: `subagent:${sub.subagentId ?? 'current'}`,
        label: `${t('agent.profile.subagent')} ${
          sub.subagentName || subagentProfileLabel(sub.subagentProfile)
        }`,
        // The subagent crumb is always the current page (the view renders only
        // with a subagent active), so it carries no click handler.
      });
    }
    return out.map((c, i) => ({ ...c, current: i === out.length - 1 }));
  });

  return (
    <Show when={crumbs().length > 0}>
      <nav aria-label={t('chat.breadcrumbLabel')} class={`min-w-0 ${props.class ?? ''}`}>
        {/* No leading-none here: crumb labels are block+overflow-hidden (truncate),
            and line-height:1 boxes CJK glyphs into a 13px line box, clipping their
            bottom strokes (and latin descenders). A normal line-height keeps the
            single-line row (flex-nowrap) while letting the ink breathe. */}
        <ol class="flex flex-nowrap items-center gap-1.5 min-w-0 overflow-hidden text-[13px]">
          <For each={crumbs()}>
            {(crumb, index) => (
              <>
                <Show when={index() > 0}>
                  <li
                    role="presentation"
                    aria-hidden="true"
                    class="shrink-0"
                    style={{ color: 'rgba(var(--text-base-rgb),0.38)' }}
                  >
                    <Icon name="chevron-right" size={12} />
                  </li>
                </Show>
                <li class="min-w-0">
                  <Show
                    when={!crumb.current && crumb.onClick}
                    fallback={
                      <span
                        aria-current={crumb.current ? 'page' : undefined}
                        class="block max-w-[260px] truncate font-medium"
                        style={{ color: 'rgba(var(--text-base-rgb),0.85)' }}
                      >
                        {crumb.label}
                      </span>
                    }
                  >
                    <button
                      type="button"
                      class="block max-w-[220px] truncate rounded px-0.5 text-[rgba(var(--text-base-rgb),0.48)] transition-colors hover:text-[rgba(var(--text-base-rgb),0.85)] hover:underline"
                      onClick={() => crumb.onClick?.()}
                    >
                      {crumb.label}
                    </button>
                  </Show>
                </li>
              </>
            )}
          </For>
        </ol>
      </nav>
    </Show>
  );
};

export default TopicBreadcrumb;

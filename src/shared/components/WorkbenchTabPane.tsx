/**
 * Right column of the workbench shell: 40px tab strip (room for the window
 * controls on the right) above the `chat-tab-page` content surface. Mirrors
 * ChatPage's right column structure so all workbench pages share one frame.
 */
import { Component, type JSX } from 'solid-js';
import PageTabStrip, { type PageTab } from './PageTabStrip';

export interface WorkbenchTabPaneProps {
  tabs: PageTab[];
  onActivate: (key: string) => void;
  onClose: (key: string) => void;
  children: JSX.Element;
}

const WorkbenchTabPane: Component<WorkbenchTabPaneProps> = (props) => (
  <div
    class="flex-1 flex flex-col min-w-0 min-h-0 rounded-[10px] overflow-hidden"
    style={{ background: 'var(--tabs-bar-bg)' }}
  >
    <div class="flex items-end h-10 shrink-0 pl-0.5 pr-[108px] pt-1.5 [app-region:drag] select-none">
      <PageTabStrip tabs={props.tabs} onActivate={props.onActivate} onClose={props.onClose} />
      <div class="flex-1 h-full min-w-[24px] [app-region:drag]" />
    </div>
    <div
      class="chat-tab-page flex-1 flex flex-col min-w-0 min-h-0 rounded-t-[10px]"
      style={{ background: 'var(--tabs-page-bg)' }}
    >
      {props.children}
    </div>
  </div>
);

export default WorkbenchTabPane;

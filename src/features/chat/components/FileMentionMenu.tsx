/**
 * @ file-reference popup for the chat composer.
 *
 * Opens when `@` is typed at the start of the input or after whitespace while a
 * project is active, lists workspace files (fetched through the bounded backend
 * scan, cached per project for a short TTL), fuzzy-filters as the query grows,
 * and inserts `@relative/path` on selection. The Agent reads the referenced file
 * through its file tools; the mention is plain text in the persisted message.
 *
 * Interaction mirrors SlashCommandMenu: ↑↓ navigate, Enter/Tab insert, Escape
 * closes; a capture-phase listener prevents Enter from sending the message while
 * the menu owns the key.
 */
import { Component, For, Show, createEffect, createMemo, createSignal, onCleanup } from 'solid-js';
import { Portal } from 'solid-js/web';
import { listProjectFiles } from '../../../core/api/project';
import { t } from '../../../core/i18n';
import Icon from '../../../shared/components/Icon';
import {
  extractMentionQuery,
  mentionBasename,
  mentionDirname,
  rankProjectFiles,
} from '../utils/fileMention';

interface FileMentionMenuProps {
  /** Textarea DOM ref (positioning + caret reads/writes). */
  textareaRef: HTMLTextAreaElement | undefined;
  /** Current textarea text. */
  inputMessage: string;
  /** Textarea text setter. */
  setInputMessage: (value: string) => void;
  /** Root of the active project; null disables @ references (plain chat). */
  projectPath: string | null;
}

/** Menu entries rendered per query; ranking itself caps at the same number. */
const VISIBLE_LIMIT = 50;
/** File lists are reused while the user keeps composing; refreshed after this. */
const FILE_LIST_TTL_MS = 30_000;

/** Project-path → file list cache shared by remounts (topic switches, subagent view). */
const fileListCache = new Map<string, { at: number; files: string[] }>();

const FileMentionMenu: Component<FileMentionMenuProps> = (props) => {
  const [open, setOpen] = createSignal(false);
  const [query, setQuery] = createSignal('');
  const [mentionStart, setMentionStart] = createSignal(0);
  const [selectedIndex, setSelectedIndex] = createSignal(0);
  const [menuStyle, setMenuStyle] = createSignal<Record<string, string>>({});
  const [files, setFiles] = createSignal<string[]>([]);
  const [loading, setLoading] = createSignal(false);
  const [loadFailed, setLoadFailed] = createSignal(false);
  let menuRef: HTMLDivElement | undefined;
  /** Path with an in-flight request; prevents duplicate loads from repeated renders. */
  let pendingPath: string | null = null;
  /** Monotonic token: a project switch mid-request discards the stale response. */
  let loadToken = 0;

  const matchedFiles = createMemo(() => rankProjectFiles(files(), query(), VISIBLE_LIMIT));

  const close = () => {
    setOpen(false);
    setQuery('');
    setSelectedIndex(0);
  };

  const updatePosition = () => {
    const ta = props.textareaRef;
    if (!ta) return;
    const rect = ta.getBoundingClientRect();
    setMenuStyle({
      left: `${rect.left}px`,
      bottom: `${window.innerHeight - rect.top + 8}px`,
      width: `${rect.width}px`,
    });
  };

  const loadFiles = async (path: string) => {
    const token = ++loadToken;
    pendingPath = path;
    setFiles([]);
    setLoading(true);
    setLoadFailed(false);
    try {
      const list = await listProjectFiles(path);
      fileListCache.set(path, { at: Date.now(), files: list });
      if (token !== loadToken) return;
      setFiles(list);
    } catch (err) {
      if (token !== loadToken) return;
      setLoadFailed(true);
      console.error('[file-mention] failed to list project files:', err);
    } finally {
      if (token === loadToken) {
        pendingPath = null;
        setLoading(false);
      }
    }
  };

  // Lazily fetch the active project's file list the first time the menu opens
  // (or when the project changes), reusing the cache within the TTL.
  createEffect(() => {
    if (!open()) return;
    const path = props.projectPath;
    if (!path) {
      loadToken++;
      pendingPath = null;
      setFiles([]);
      close();
      return;
    }
    if (pendingPath === path) return;
    const cached = fileListCache.get(path);
    if (cached && Date.now() - cached.at < FILE_LIST_TTL_MS) {
      // A previous project's request may still be in flight: invalidate it so its
      // late response cannot replace this project's cached list.
      loadToken++;
      pendingPath = null;
      setFiles(cached.files);
      setLoading(false);
      setLoadFailed(false);
      return;
    }
    void loadFiles(path);
  });

  // Detect the mention token under the caret on every input change.
  createEffect(() => {
    const text = props.inputMessage;
    const ta = props.textareaRef;
    if (!ta) return;
    const hit = extractMentionQuery(text, ta.selectionStart ?? text.length);
    if (!hit || !props.projectPath) {
      close();
      return;
    }
    setQuery(hit.query);
    setMentionStart(hit.start);
    setSelectedIndex(0);
    setOpen(true);
    updatePosition();
  });

  const selectFile = (path: string) => {
    const ta = props.textareaRef;
    if (!ta) return;
    const text = props.inputMessage;
    const cursorPos = ta.selectionStart ?? text.length;
    const start = mentionStart();
    const before = text.slice(0, start);
    const after = text.slice(cursorPos);
    // Trailing space lets the user keep typing the sentence; when the next
    // character is already whitespace the token simply ends there.
    const inserted = `@${path}${after.length === 0 || !/^\s/.test(after) ? ' ' : ''}`;
    props.setInputMessage(before + inserted + after);
    const caret = before.length + inserted.length;
    requestAnimationFrame(() => {
      ta.focus();
      ta.setSelectionRange(caret, caret);
      ta.scrollTop = ta.scrollHeight;
    });
    close();
  };

  const handleKeyDown = (e: KeyboardEvent) => {
    if (!open()) return;
    // IME composition owns Enter/arrows; never steal them mid-composition.
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close();
      return;
    }
    // Without results, let the composer handle Enter/arrows normally.
    if (matchedFiles().length === 0) return;
    // Modified Enter keeps its composer meaning (newline).
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey || e.shiftKey)) return;

    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault();
        e.stopPropagation();
        setSelectedIndex((i) => Math.min(i + 1, matchedFiles().length - 1));
        scrollToSelected();
        break;
      case 'ArrowUp':
        e.preventDefault();
        e.stopPropagation();
        setSelectedIndex((i) => Math.max(i - 1, 0));
        scrollToSelected();
        break;
      case 'Enter':
      case 'Tab': {
        e.preventDefault();
        e.stopPropagation();
        const file = matchedFiles()[selectedIndex()];
        if (file) selectFile(file);
        break;
      }
    }
  };

  const scrollToSelected = () => {
    requestAnimationFrame(() => {
      const el = menuRef?.querySelector('[data-selected="true"]') as HTMLElement | null;
      el?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    });
  };

  // Capture-phase key handling while the menu is open (beats the composer's Enter-to-send).
  createEffect(() => {
    if (open()) document.addEventListener('keydown', handleKeyDown, true);
    else document.removeEventListener('keydown', handleKeyDown, true);
  });

  const onScrollOrResize = () => {
    if (open()) updatePosition();
  };

  createEffect(() => {
    if (open()) {
      window.addEventListener('scroll', onScrollOrResize, true);
      window.addEventListener('resize', onScrollOrResize);
    } else {
      window.removeEventListener('scroll', onScrollOrResize, true);
      window.removeEventListener('resize', onScrollOrResize);
    }
  });

  const onDocClick = (e: MouseEvent) => {
    if (open() && menuRef && !menuRef.contains(e.target as Node)) close();
  };

  createEffect(() => {
    if (open()) document.addEventListener('mousedown', onDocClick);
    else document.removeEventListener('mousedown', onDocClick);
  });

  onCleanup(() => {
    document.removeEventListener('keydown', handleKeyDown, true);
    document.removeEventListener('mousedown', onDocClick);
    window.removeEventListener('scroll', onScrollOrResize, true);
    window.removeEventListener('resize', onScrollOrResize);
  });

  return (
    <Portal>
      <div
        ref={menuRef}
        class="menu-surface fixed z-[9998] max-h-[280px] overflow-y-auto border border-[rgba(var(--border-rgb),0.08)] rounded-[10px] p-1.5 bg-[var(--popup-bg)] backdrop-blur-[24px] shadow-[0_0_0_1px_var(--border-dim),0_8px_32px_rgba(0,0,0,0.5)] transition-all duration-100 ease-out"
        style={{ ...menuStyle(), animation: 'slash-menu-in 0.1s ease-out' }}
        classList={{
          'invisible opacity-0 translate-y-1 pointer-events-none': !open(),
          'visible opacity-100 translate-y-0 pointer-events-auto': open(),
        }}
      >
        <Show when={loading()}>
          <div class="px-2.5 py-[7px] text-[11px] text-[rgba(var(--text-base-rgb),0.35)]">
            {t('chat.fileMention.loading')}
          </div>
        </Show>
        <Show when={!loading() && loadFailed()}>
          <div class="px-2.5 py-[7px] text-[11px] text-[var(--color-danger)]">
            {t('chat.fileMention.loadFailed')}
          </div>
        </Show>
        <Show when={!loading() && !loadFailed() && matchedFiles().length === 0}>
          <div class="px-2.5 py-[7px] text-[11px] text-[rgba(var(--text-base-rgb),0.35)]">
            {t('chat.fileMention.noResults')}
          </div>
        </Show>
        <For each={matchedFiles()}>
          {(path, idx) => {
            const isSelected = () => idx() === selectedIndex();
            const dir = mentionDirname(path);
            return (
              <div
                data-selected={isSelected()}
                title={path}
                class={`flex items-center gap-2 px-2.5 py-[7px] rounded-md cursor-pointer transition-colors duration-[80ms] ${isSelected() ? 'bg-[rgba(var(--overlay-rgb),0.1)]' : 'hover:bg-[var(--hover-bg)]'}`}
                onClick={() => selectFile(path)}
                onMouseEnter={() => setSelectedIndex(idx())}
              >
                <Icon name="file" size={13} class="shrink-0 opacity-50" />
                <span class="text-[13px] font-medium text-[rgba(var(--text-base-rgb),0.85)] whitespace-nowrap shrink-0 max-w-[55%] overflow-hidden text-ellipsis">
                  {mentionBasename(path)}
                </span>
                <Show when={dir}>
                  <span class="text-[11px] text-[rgba(var(--text-base-rgb),0.3)] whitespace-nowrap overflow-hidden text-ellipsis min-w-0">
                    {dir}
                  </span>
                </Show>
              </div>
            );
          }}
        </For>
        <div class="flex items-center justify-center gap-4 px-4 pt-2 pb-2.5 border-t border-t-[rgba(var(--border-rgb),0.04)] text-[10px] text-[rgba(var(--text-base-rgb),0.2)]">
          <span>
            <kbd>↑↓</kbd> {t('command.palette.hintNavigate')}
          </span>
          <span>
            <kbd>Enter</kbd> {t('common.select')}
          </span>
          <span>
            <kbd>Esc</kbd> {t('command.palette.hintClose')}
          </span>
        </div>
      </div>
    </Portal>
  );
};

export default FileMentionMenu;

/**
 * TooltipHost native-title suppression tests.
 *
 * The custom tooltip replaces `title` bubbles. Removing only the hovered
 * element's title made the browser fall back to the nearest titled ancestor
 * (e.g. a tab around its close button) and paint that native bubble next to
 * ours. Reactive re-renders can also put `title` back mid-hover.
 *
 * @vitest-environment happy-dom
 */
import { afterEach, describe, expect, it } from 'vitest';
import { render } from 'solid-js/web';
import TooltipHost from './TooltipHost';

let dispose: (() => void) | undefined;

// ES2020 target: Promise.withResolvers is unavailable.
const delay = (ms: number): Promise<void> =>
  new Promise((resolve) => {
    setTimeout(resolve, ms);
  });

const mount = async (): Promise<void> => {
  const host = document.createElement('div');
  document.body.appendChild(host);
  dispose = render(() => TooltipHost({}), host);
  // Let onMount attach the document listeners.
  await delay(0);
};

const fire = (type: string, target: EventTarget, relatedTarget?: EventTarget | null): void => {
  const event = new MouseEvent(type, { bubbles: true });
  if (relatedTarget !== undefined) {
    Object.defineProperty(event, 'relatedTarget', { value: relatedTarget });
  }
  target.dispatchEvent(event);
};

afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.body.innerHTML = '';
});

describe('TooltipHost title suppression', () => {
  it('removes the trigger and ancestor titles and restores them on leave', async () => {
    await mount();
    const tab = document.createElement('div');
    tab.setAttribute('title', 'playground · Agent tool test');
    const close = document.createElement('button');
    close.setAttribute('title', '关闭');
    tab.appendChild(close);
    document.body.appendChild(tab);

    fire('pointerover', close);
    expect(close.hasAttribute('title')).toBe(false);
    expect(tab.hasAttribute('title')).toBe(false);

    await delay(400);
    expect(document.querySelector('.app-tooltip')?.textContent).toBe('关闭');

    // A reactive re-render re-applying title must be stripped again.
    close.setAttribute('title', '关闭');
    await delay(0);
    expect(close.hasAttribute('title')).toBe(false);

    fire('pointerout', close, document.body);
    expect(close.getAttribute('title')).toBe('关闭');
    expect(tab.getAttribute('title')).toBe('playground · Agent tool test');
  });
});

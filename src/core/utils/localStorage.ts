// Single localStorage guard for plain (non-TTL) store persistence.
// cache.ts serves validated/memoized JSON caches — a different job; both
// live in core/utils and nothing else may hand-roll a try/catch around
// localStorage.
export const safeGet = (key: string): string | null => {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
};

export const safeRemove = (key: string): void => {
  try {
    localStorage.removeItem(key);
  } catch {
    /* restricted storage: session-only behavior */
  }
};

export const safeSet = (key: string, value: string): void => {
  try {
    localStorage.setItem(key, value);
  } catch {
    /* restricted storage: session-only behavior */
  }
};

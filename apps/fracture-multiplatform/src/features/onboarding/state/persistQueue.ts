export const ONBOARDING_PERSIST_DEBOUNCE_MS = 300;

export type PersistWriter<T> = (value: T) => Promise<void>;

export interface PersistQueue<T> {
  enqueue: (update: (prev: T | undefined) => T) => void;
  enqueueValue: (value: T) => void;
  flush: () => Promise<void>;
  setSave: (save: PersistWriter<T>) => void;
  dispose: () => void;
}

export function createPersistQueue<T>(
  save: PersistWriter<T>,
  debounceMs: number = ONBOARDING_PERSIST_DEBOUNCE_MS,
): PersistQueue<T> {
  let latest: T | undefined;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let pending = false;
  let writer = save;
  let chain: Promise<void> = Promise.resolve();

  const runFlush = (): Promise<void> => {
    chain = chain
      .then(async () => {
        if (!pending) {
          return;
        }
        pending = false;
        const value = latest as T;
        await writer(value);
      })
      .catch((error: unknown) => {
        console.warn("[fracture] onboarding persist failed", error);
      });
    return chain;
  };

  const schedule = () => {
    if (timer != null) {
      clearTimeout(timer);
    }
    timer = setTimeout(() => {
      timer = null;
      void runFlush();
    }, debounceMs);
  };

  return {
    enqueue(update) {
      latest = update(latest);
      pending = true;
      schedule();
    },
    enqueueValue(value) {
      latest = value;
      pending = true;
      schedule();
    },
    flush: runFlush,
    setSave(nextSave) {
      writer = nextSave;
    },
    dispose() {
      if (timer != null) {
        clearTimeout(timer);
        timer = null;
      }
      void runFlush();
    },
  };
}

import { useEffect, useMemo, useRef } from "react";

import type { AppConfig, OnboardingPersistence } from "@/types";

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

export interface ConfigWriteQueueIo {
  saveConfig: (config: AppConfig) => Promise<void>;
  getBaseline: () => AppConfig | null;
  setBaseline: (config: AppConfig) => void;
}

export interface ConfigWriteQueue {
  /**
   * Load a fresh config and make it the baseline. The `load` read runs inside
   * the queue slot, after every earlier write has landed, so a reload can never
   * observe (or resurrect) a pre-save config. Resolves with the loaded config
   * and marks the queue hydrated.
   */
  resetBaseline: (
    load: () => Promise<AppConfig>,
    onLoaded?: (config: AppConfig) => void,
  ) => Promise<AppConfig>;
  /**
   * Run a service-side config mutation (IPC that changes config on disk) and
   * reload the baseline in the same slot, so no queued write interleaves
   * between the mutation and the reload. The reload always runs, even when the
   * task throws (the task error is rethrown afterwards). `config` is null only
   * when the reload itself failed. `onLoaded` runs inside the slot right after
   * the baseline is set.
   */
  runExclusive: <T>(
    task: () => Promise<T>,
    reload: () => Promise<AppConfig>,
    onLoaded?: (config: AppConfig) => void,
  ) => Promise<{ result: T; config: AppConfig | null }>;
  /** Resolve writers still waiting for hydration without writing (unmount). */
  cancelPending: () => void;
  /** Persist an onboarding patch over the latest baseline at write time. */
  writeOnboarding: (next: OnboardingPersistence) => Promise<void>;
  /** Persist a full config built from the latest baseline; `after` runs inside the queue slot. */
  writeConfig: (
    build: (latest: AppConfig | null) => AppConfig,
    after?: (written: AppConfig) => Promise<void>,
  ) => Promise<AppConfig>;
}

/**
 * Single serial writer for `saveConfig`. Every desktop writer (onboarding flush,
 * network/tuning save, apply) goes through it so overlapping writes cannot
 * clobber each other with a stale baseline.
 */
export function createConfigWriteQueue(io: ConfigWriteQueueIo): ConfigWriteQueue {
  let tail: Promise<unknown> = Promise.resolve();
  let hydrated = io.getBaseline() !== null;
  // Writers that arrive before the first baseline load park here; they resolve
  // `true` on hydration or `false` when cancelled so no promise leaks past unmount.
  let waiters: Array<(hydrated: boolean) => void> = [];

  function settleWaiters(value: boolean) {
    const pending = waiters;
    waiters = [];
    for (const resolve of pending) {
      resolve(value);
    }
  }

  function enqueue<T>(task: () => Promise<T>): Promise<T> {
    const run = tail.then(task, task);
    tail = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }

  return {
    resetBaseline(load, onLoaded) {
      return enqueue(async () => {
        const config = await load();
        io.setBaseline(clone(config));
        onLoaded?.(config);
        hydrated = true;
        settleWaiters(true);
        return config;
      });
    },
    runExclusive(task, reload, onLoaded) {
      return enqueue(async () => {
        type Outcome<R> = { ok: true; value: R } | { ok: false; error: unknown };
        let outcome: Outcome<Awaited<ReturnType<typeof task>>>;
        try {
          outcome = { ok: true, value: await task() };
        } catch (error) {
          outcome = { ok: false, error };
        }
        let config: AppConfig | null = null;
        try {
          config = await reload();
          io.setBaseline(clone(config));
          onLoaded?.(config);
        } catch (reloadError) {
          console.warn("[fracture] config reload after exclusive task failed", reloadError);
        }
        if (!outcome.ok) {
          throw outcome.error;
        }
        return { result: outcome.value, config };
      });
    },
    cancelPending() {
      settleWaiters(false);
    },
    async writeOnboarding(next) {
      if (!hydrated) {
        const ok = await new Promise<boolean>((resolve) => {
          waiters.push(resolve);
        });
        if (!ok) {
          return;
        }
      }
      await enqueue(async () => {
        const baseline = io.getBaseline();
        if (!baseline) {
          return;
        }
        const payload: AppConfig = { ...clone(baseline), onboarding: clone(next) };
        await io.saveConfig(payload);
        io.setBaseline(clone(payload));
      });
    },
    writeConfig(build, after) {
      return enqueue(async () => {
        const payload = build(io.getBaseline());
        await io.saveConfig(payload);
        io.setBaseline(clone(payload));
        if (after) {
          await after(payload);
        }
        return payload;
      });
    },
  };
}

export function useConfigWriteQueue(io: ConfigWriteQueueIo): ConfigWriteQueue {
  // Read io at call time so a test spy or HMR swap of `saveConfig` is honoured.
  const ioRef = useRef(io);
  ioRef.current = io;
  const queue = useMemo(
    () =>
      createConfigWriteQueue({
        saveConfig: (config) => ioRef.current.saveConfig(config),
        getBaseline: () => ioRef.current.getBaseline(),
        setBaseline: (config) => ioRef.current.setBaseline(config),
      }),
    [],
  );
  useEffect(() => () => queue.cancelPending(), [queue]);
  return queue;
}

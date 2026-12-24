import { emptyProgress, parseProgress } from "./engine.js?v=0d74c17a86";

export const STORE_KEY = "tenkacloud.trace-lab.v1";

/**
 * 端末内の記録。読めない・書けないときは黙って続けず、problem で画面に知らせる。
 *   "blocked"  : ブラウザが保存を許していない
 *   "damaged"  : 保存されていた記録の形が違い、読めなかった
 */
export function openStore(storage) {
  let progress = emptyProgress();
  let problem = null;
  try {
    const saved = storage.getItem(STORE_KEY);
    if (saved !== null) {
      const parsed = parseProgress(saved);
      if (parsed) progress = parsed;
      else problem = "damaged";
    }
  } catch {
    problem = "blocked";
  }

  return {
    get progress() {
      return progress;
    },
    get problem() {
      return problem;
    },
    save(next) {
      progress = next;
      try {
        storage.setItem(STORE_KEY, JSON.stringify(next));
      } catch {
        problem = "blocked";
      }
    },
    reset() {
      progress = emptyProgress();
      try {
        storage.removeItem(STORE_KEY);
        problem = null;
      } catch {
        problem = "blocked";
      }
    },
  };
}

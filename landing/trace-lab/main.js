import { mountLab } from "./app.js?v=0d74c17a86";
import { CONCEPTS } from "./concepts.js?v=0d74c17a86";
import { EPISODES } from "./episodes/index.js?v=0d74c17a86";
import { SEASON } from "./season.js?v=0d74c17a86";
import { openStore } from "./store.js?v=0d74c17a86";

// localStorage は、設定によっては読むだけで例外になる。openStore の中で扱えるように包む。
const storage = {
  getItem: (key) => localStorage.getItem(key),
  setItem: (key, value) => localStorage.setItem(key, value),
  removeItem: (key) => localStorage.removeItem(key),
};

mountLab({ episodes: EPISODES, concepts: CONCEPTS, season: SEASON, store: openStore(storage) });

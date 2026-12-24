import { mountLab } from "./app.js?v=aac25d202e";
import { CONCEPTS } from "./concepts.js?v=aac25d202e";
import { EPISODES } from "./episodes/index.js?v=aac25d202e";
import { SEASON } from "./season.js?v=aac25d202e";
import { openStore } from "./store.js?v=aac25d202e";

// localStorage は、設定によっては読むだけで例外になる。openStore の中で扱えるように包む。
const storage = {
  getItem: (key) => localStorage.getItem(key),
  setItem: (key, value) => localStorage.setItem(key, value),
  removeItem: (key) => localStorage.removeItem(key),
};

mountLab({ episodes: EPISODES, concepts: CONCEPTS, season: SEASON, store: openStore(storage) });

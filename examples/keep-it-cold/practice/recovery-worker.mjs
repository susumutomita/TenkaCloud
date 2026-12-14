import {runRecovery} from "./recovery-runtime.mjs";
async function load(name) {
  const response=await fetch(new URL(name,import.meta.url),{credentials:"omit"});
  if (!response.ok || !response.body) throw new Error("Missing Python runtime asset");
  const data=new Response(response.body.pipeThrough(new DecompressionStream("gzip")));
  return await data.arrayBuffer();
}
self.onmessage=async({data})=>{
  try { self.postMessage({result:await runRecovery(data.snapshot,load,data.event)}); }
  catch { self.postMessage({error:"Pythonの復旧確認を完了できませんでした。"}); }
};

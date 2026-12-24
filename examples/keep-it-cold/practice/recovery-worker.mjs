import {runRecovery} from "./recovery-runtime.mjs";
async function load(name) {
  const response=await fetch(new URL(name,import.meta.url),{credentials:"omit"});
  if (!response.ok || !response.body) throw new Error("Missing Python runtime asset");
  const data=new Response(response.body.pipeThrough(new DecompressionStream("gzip")));
  return await data.arrayBuffer();
}
self.onmessage=async({data})=>{
  // From "started" on, the time belongs to the player's code, not to this page.
  const started=()=>self.postMessage({started:true});
  try { self.postMessage({result:await runRecovery(data.snapshot,load,data.cases,started)}); }
  catch { self.postMessage({error:"Python runtime unavailable"}); }
};

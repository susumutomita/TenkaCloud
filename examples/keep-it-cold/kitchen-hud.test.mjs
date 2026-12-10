import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {fresh, LIMIT} from './web/engine.js';
import {advanceGame} from './web/player.js';
import {kitchenHud, MAX_LOSS} from './web/kitchen.js';

test('one food slot stays put as it spoils and the wallet loses fill without rounding away the first loss',()=>{
 let s=advanceGame(fresh(),'start');
 const start=kitchenHud(s);
 assert.equal(start.rows.flatMap(x=>x.slots).length,10);
 assert.equal(start.wallet.reduce((sum,v)=>sum+v),8);
 while(!s.lost&&s.t<LIMIT)s=advanceGame(s,'tick');
 const first=kitchenHud(s);
 assert.equal(first.rows[0].id,'ice');
 assert.deepEqual(first.rows[0].slots,['waste','stock','stock']);
 assert.equal(first.total,1350);
 assert.ok(first.wallet.at(-1)<1);
 for(let i=s.t;i<LIMIT;i++)s=advanceGame(s,'tick');
 const end=kitchenHud(s);
 assert.equal(end.total,MAX_LOSS);
 assert.ok(end.rows.flatMap(x=>x.slots).every(x=>x==='waste'));
 assert.ok(end.wallet.every(x=>x===0));
 assert.equal(end.missed,15);
});

test('showing the kitchen never needs unfolding food or cash descriptions',()=>{
 const html=readFileSync(new URL('./web/index.html',import.meta.url),'utf8');
 assert.doesNotMatch(html,/食材の内訳|営業損失の内訳|世界の通信に、赤い一筋|12:00 OPEN/);
 assert.match(html,/冷蔵庫を見に行く/);
 const start=html.indexOf('id="kitchenHud"');
 const end=html.indexOf('</section>', start);
 assert.ok(start>=0 && end>start);
 const hud=html.slice(start,end);
 assert.doesNotMatch(hud,/<details|<p>/);
 assert.match(hud,/foodBoard/);
 assert.match(hud,/walletMeter/);
});

test('three-minute browser round loses ingredients in staggered batches with gratin the last reserve',()=>{
 let s=advanceGame(fresh(),'start');
 const firstLosses={};
 for(let i=1;i<=LIMIT;i++){
  const next=advanceGame(s,'tick');
  for(const [id,batch] of Object.entries(next.food)){
   const lost=batch.lost-s.food[id].lost;
   assert.ok(lost===0||lost===3);
   if(lost&&!firstLosses[id])firstLosses[id]=i;
  }
  if(i===84){
   assert.equal(next.stock,3);
   assert.equal(next.food.gratin.stock,3);
  }
  s=next;
 }
 assert.deepEqual(firstLosses,{ice:16,tuna:28,choc:35,gratin:49});
 assert.equal(s.t,LIMIT);
 assert.equal(s.phase,'fail');
 assert.equal(s.stock,0);
});

test('a paced browser recovery can save food after more than two minutes',()=>{
 const act=(s,...steps)=>steps.reduce(advanceGame,s);
 const tick=(s,n)=>Array(n).fill('tick').reduce(advanceGame,s);
 let s=act(fresh(),'start');
 s=act(tick(s,21),'local-cool');
 s=act(tick(s,10),'local-cool');
 s=act(tick(s,10),'local-cool');
 s=act(tick(s,4),'local-cool','app-fix');
 s=act(tick(s,10),'local-cool');
 s=tick(s,18);
 assert.ok(s.lost>0);
 s=act(s,'bucket-private','ops-fix','app-fix','local-cool','check');
 assert.equal(s.t,73);
 assert.equal(s.phase,'win');
 assert.ok(s.stock>=3);
});

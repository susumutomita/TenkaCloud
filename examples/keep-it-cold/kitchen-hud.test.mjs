import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {fresh} from './web/engine.js';
import {advanceGame} from './web/player.js';
import {kitchenHud, MAX_LOSS} from './web/kitchen.js';

test('one food slot stays put as it spoils and the wallet loses fill without rounding away the first loss',()=>{
 let s=advanceGame(fresh(),'start');
 const start=kitchenHud(s);
 assert.equal(start.rows.flatMap(x=>x.slots).length,8);
 assert.equal(start.wallet.reduce((sum,v)=>sum+v),8);
 while(!s.lost&&s.t<75)s=advanceGame(s,'tick');
 const first=kitchenHud(s);
 assert.equal(first.rows[0].id,'ice');
 assert.deepEqual(first.rows[0].slots,['waste','stock','stock']);
 assert.equal(first.total,1350);
 assert.ok(first.wallet.at(-1)<1);
 for(let i=s.t;i<75;i++)s=advanceGame(s,'tick');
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
 const hud=html.slice(html.indexOf('id="kitchenHud"'),html.indexOf('class="workspace"'));
 assert.doesNotMatch(hud,/<details|<p>/);
 assert.match(hud,/foodBoard/);
 assert.match(hud,/walletMeter/);
});

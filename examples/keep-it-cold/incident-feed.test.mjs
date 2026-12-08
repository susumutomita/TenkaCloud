import test from 'node:test';
import assert from 'node:assert/strict';
import {fresh,inspect} from './web/engine.js';
import {advanceGame} from './web/player.js';
import {teamMessages} from './web/incident-feed.js';
import {inboundFlow,routes} from './web/heat-map.js';
import {inquiry} from './web/lab-workflow.js';
const step=(s,n)=>Array.from({length:n}).reduce(v=>advanceGame(v,'tick'),s);
const flows=s=>routes.map((r,i)=>inboundFlow(s,r.id,i));
test('one suspicious arc grows without coloring ordinary traffic as suspicious',()=>{
 const start=advanceGame(fresh(),'start');
 assert.equal(flows(start).filter(x=>x==='threat').length,1);
 assert.equal(flows(step(start,16)).filter(x=>x==='threat').length,4);
 assert.ok(flows(step(start,30)).includes('background'));
 const patched=advanceGame(start,'app-fix');
 assert.ok(!flows(patched).includes('threat'));
});
test('team chat matches events in the game evidence, including the distinct second source',()=>{
 const start=advanceGame(fresh(),'start');
 assert.equal(teamMessages(start)[0].event,'EVT-00');
 assert.equal(inquiry('logs EVT-00'),'event');
 assert.ok(inspect(start,'app').some(row=>row.startsWith('EVT-00')));
 const patched=['app-fix','local-cool'].reduce(advanceGame,start);
 assert.ok(!teamMessages(step(patched,6)).some(row=>row.key==='again'));
 const second=step(patched,7), msg=teamMessages(second).find(row=>row.key==='again');
 assert.ok(inspect(second,'ops').some(row=>row.startsWith(msg.event)));
 assert.equal(inquiry('logs EVT-00; ls'),null);
});

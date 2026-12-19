import assert from 'node:assert/strict';
import test from 'node:test';
import {advance,fresh} from './web/engine.js';
import {mayAct,newLab,inquiry,investigationRecords,matchesInvestigatedKey,preserveInvestigation} from './web/lab-workflow.js';
import {mapFlow,routes} from './web/heat-map.js';
test('mock AWS session and terminal investigation serve separate roles',()=>{
 const lab=newLab();
 assert.equal(mayAct(lab,'cool'),false);
 assert.equal(mayAct(lab,'local-cool'),true);
 lab.login=true;
 assert.equal(mayAct(lab,'cool'),false);
 assert.equal(mayAct(lab,'app-fix'),false);
 lab[inquiry(' AUDIT  APP ')]=true;
 assert.equal(mayAct(lab,'app-fix'),true);
 assert.equal(mayAct(lab,'ops-fix'),false);
 assert.equal(inquiry('app restrict'),null);
 assert.equal(inquiry('ops rollback'),null);
 assert.deepEqual(newLab(),{login:false,app:false,ops:false,preserved:false,evidenceKey:null});
});
test('simulated map distinguishes local containment, total cut and restored monitoring',()=>{
 const begin=advance(fresh(),'start');
 assert.equal(routes.length,21);
 assert.deepEqual(mapFlow(begin),{inbound:'threat',outbound:'threat',telemetry:'normal'});
 assert.deepEqual(mapFlow(advance(begin,'verified')),{inbound:'threat',outbound:'blocked',telemetry:'normal'});
 const cut=advance(begin,'offline');
 assert.deepEqual(mapFlow(cut),{inbound:'threat',outbound:'off',telemetry:'off'});
 const reconnected=advance(advance(cut,'reconnect'),'tick');
 assert.deepEqual(mapFlow(reconnected),{inbound:'threat',outbound:'blocked',telemetry:'normal'});
 const fixed=['app-fix','ops-fix','open','local-cool','check'].reduce(advance,reconnected);
 assert.deepEqual(mapFlow(fixed),{inbound:'blocked',outbound:'normal',telemetry:'normal'});
});

test('players cannot disconnect monitoring in this edition',async()=>{
 const {acceptsInGame,mayAct,newLab}=await import('./web/lab-workflow.js');
 for(const action of ['offline','reconnect','verified','open','cool']){
  assert.equal(acceptsInGame(action),false);
  assert.equal(mayAct({...newLab(),login:true,app:true,ops:true},action),false);
 }
 assert.equal(mayAct(newLab(),'local-cool'),true);
});

test("AWS containment requires preserved evidence, not just opening the log", () => {
  const lab = { ...newLab(), login: true, ops: true };
  for (const action of ["bucket-private", "ops-fix"]) {
    assert.equal(mayAct(lab, action), false);
    assert.equal(mayAct({ ...lab, preserved: true, evidenceKey: "TRAINING-KEY-01" }, action), true);
    assert.equal(mayAct({ ...lab, preserved: true, login: false }, action), false);
  }
  assert.equal(mayAct(lab, "local-cool"), true);
});

test("investigation rejects blank and unrelated records, and retry follows the changed evidence", () => {
  const event = { t: 10 };
  const first = investigationRecords(event, 0);
  const retry = investigationRecords(event, 1);
  assert.deepEqual(first.map((row) => row.id), retry.map((row) => row.id));
  const lab = { ...newLab(), login: true, ops: true };
  for (const choice of ["", "a", "c"]) {
    assert.equal(preserveInvestigation(lab, first, choice, event.t), false);
    assert.equal(mayAct(lab, "ops-fix"), false);
  }
  assert.equal(preserveInvestigation(lab, first, "b", event.t - 1), false);
  assert.equal(preserveInvestigation(lab, first, "b", event.t), true);
  assert.equal(matchesInvestigatedKey(lab, "TRAINING-KEY-01"), true);
  const next = { ...newLab(), login: true, ops: true };
  assert.equal(preserveInvestigation(next, retry, "b", event.t), false);
  assert.equal(matchesInvestigatedKey(next, lab.evidenceKey), false);
  assert.equal(preserveInvestigation(next, retry, "c", event.t), true);
  assert.equal(matchesInvestigatedKey(next, lab.evidenceKey), false);
  assert.equal(matchesInvestigatedKey(next, "TRAINING-KEY-02"), true);
});

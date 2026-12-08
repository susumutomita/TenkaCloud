import assert from 'node:assert/strict';
import test from 'node:test';
import {advance,fresh} from './web/engine.js';
import {connectionReadout,roundSummary,secondsRemaining} from './web/outcome.js';
const tick=(s,n)=>{for(let i=0;i<n;i++){s=advance(s,'tick');}return s;};
const play=(...steps)=>steps.reduce(advance,fresh());

test('clock runs for 2:15 and stops at zero',()=>{
 assert.equal(secondsRemaining(0),135);
 assert.equal(secondsRemaining(75),0);
 assert.equal(secondsRemaining(100),0);
});
test('outcome requires verified operations and reports zero qualifying points on timeout',()=>{
 const fail=tick(play('start','verified','local-cool','app-fix','ops-fix'),75);
 const win=tick(play('start','cool','app-fix','ops-fix','check'),75);
 assert.deepEqual(roundSummary(fail).checks.map(x=>x[1]),[true,true,false,true]);
 assert.equal(roundSummary(fail).points,0);
 assert.deepEqual(roundSummary(win).checks.map(x=>x[1]),[true,true,true,true]);
 assert.equal(roundSummary(win).points,100);
 assert.equal(roundSummary(fresh()),null);
});
test('readout never conflates the cloud request and device setting with a measurement',()=>{
 const s=tick(play('start','verified','local-cool'),9);
 assert.deepEqual([connectionReadout(s).cloud,connectionReadout(s).setPoint],['70℃','4℃']);
 assert.notEqual(connectionReadout(s).kitchen,'4℃');
});

test('restoring both cold zones after losing all stock is not a business recovery',()=>{
 const late=tick(play('start'),20);
 const end=tick(['app-fix','ops-fix','cool','check'].reduce(advance,late),75);
 assert.equal(end.phase,'fail');assert.equal(end.stock,0);
 assert.equal(roundSummary(end).title,'冷却は復旧、営業は再開できない');
});

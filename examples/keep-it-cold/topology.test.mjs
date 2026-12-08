import assert from 'node:assert/strict';
import test from 'node:test';
import {fresh,advance} from './web/engine.js';
import {edgesFor} from './web/topology.js';
const state=()=>advance(fresh(),'start');
test('cloud compromise reaches MCU only through the connected settings link',()=>{
 const s=state();
 assert.equal(s.appTarget,70);assert.equal(s.target,70);
 assert.deepEqual(edgesFor(s),{ingress:'attack',settings:'attack',telemetry:'normal'});
 const cut=advance(advance(s,'offline'),'cool');
 assert.deepEqual(edgesFor(cut),{ingress:'blocked',settings:'off',telemetry:'off'});
 assert.equal(cut.appTarget,4);assert.equal(cut.target,70);
 const fixed=advance(advance(cut,'local-cool'),'reconnect');
 assert.equal(fixed.target,4);
 assert.deepEqual(edgesFor(fixed),{ingress:'blocked',settings:'blocked',telemetry:'normal'});
});

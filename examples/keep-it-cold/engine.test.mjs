import assert from 'node:assert/strict';
import test from 'node:test';
import {advance,fresh,inspect} from './web/engine.js';
import {connectionReadout} from './web/outcome.js';
const tick=(s,n)=>{for(let i=0;i<n;i++){s=advance(s,'tick');}return s;};
const start=()=>advance(fresh(),'start');
const cmd=(s,...commands)=>commands.reduce(advance,s);
const fix=s=>cmd(s,'app-fix','ops-fix');
const finish=s=>tick(cmd(s,'check'),75);

test('remote reset cools first, then a repeated unauthorized command changes only the setpoint instantly',()=>{
 const s=cmd(start(),'cool');
 assert.equal(s.target,4);assert.equal(s.temp,4.7);
 const repeated=tick(s,9);
 assert.equal(repeated.target,70);assert.ok(repeated.temp<8);
 assert.match(repeated.incident.title,/本体の設定が再び70℃/);
 assert.equal(repeated.checkpoints[0].blocked,false);
});
test('local first rejects both remote causes and leaves the kitchen feed connected',()=>{
 const s=tick(cmd(start(),'verified','local-cool'),18);
 assert.deepEqual(s.checkpoints.map(x=>[x.stage,x.blocked]),[['ingress',true],['automation',true]]);
 assert.equal(s.target,4);assert.equal(s.appTarget,70);
 assert.equal(connectionReadout(s).monitoring,true);
 assert.equal(s.sample.t,18);
});
test('切断時は本体設定は変わらず、厨房は最後の測定値を保持する',()=>{
 const before=tick(start(),2);
 let s=tick(cmd(before,'offline','cool'),1);
 assert.equal(s.target,70);assert.equal(s.appTarget,4);
 assert.equal(s.sample,before.sample);assert.notEqual(s.temp,s.sample.temp);
 assert.match(connectionReadout(s).sampleLabel,/更新停止/);
 s=tick(cmd(s,'local-cool','reconnect'),1);
 assert.equal(s.mode,'verified');assert.equal(s.target,4);
 assert.equal(s.sample.t,s.t);assert.equal(s.sample.temp,s.temp);
 assert.match(s.incident.title,/こっちでも確認できた/);
});
test('reconnect does not falsely acknowledge an old sample or apply queued settings',()=>{
 const before=tick(cmd(start(),'offline','local-cool'),18);
 assert.equal(before.appTarget,70);
 const pending=cmd(before,'reconnect');
 assert.equal(connectionReadout(pending).monitoring,false);
 assert.doesNotMatch(pending.incident.title,/こっちでも確認できた/);
 const s=cmd(tick(pending,1),'open');assert.equal(s.target,4);assert.equal(s.appTarget,70);
});
test('local or briefly offline paths preserving the same outcomes earn the same score',()=>{
 const paths=[
  cmd(fix(cmd(start(),'verified','local-cool')),'open'),
  cmd(fix(tick(cmd(start(),'offline','local-cool','reconnect'),1)),'open'),
  cmd(fix(start()),'cool'),
 ];
 for(const s of paths)assert.deepEqual(['win',100,0,0],(({phase,score,lost,missed})=>[phase,score,lost,missed])(finish(s)));
});
test('one cause fixed does not clear the other, even when the cabinet is cold',()=>{
 for(const repair of ['app-fix','ops-fix']){
  const s=cmd(start(),'verified','local-cool',repair,'open','check');
  assert.equal(s.verified,false);
  assert.equal(tick(s,90).phase,'fail');
 }
});
test('an app-side repair does not prevent the later operations-originated setting change',()=>{
 const s=tick(cmd(start(),'app-fix','cool'),18);
 assert.deepEqual(s.checkpoints.map(x=>[x.stage,x.blocked]),[['ingress',true],['automation',false]]);
 assert.equal(s.target,70);
});
test('late recovery cannot get back wasted ingredients or cancelled orders',()=>{
 const before=tick(start(),16);
 const s=finish(cmd(fix(before),'cool'));
 assert.equal(s.phase,'win');assert.ok(s.score<100);
 assert.ok(s.lost>=before.lost);assert.ok(s.missed>=before.missed);
});
test('remaining in local mode with both fixes does not count as restoring remote operation',()=>{
 const s=finish(fix(cmd(start(),'verified','local-cool')));
 assert.equal(s.phase,'fail');assert.equal(s.target,4);assert.equal(s.verified,false);
});
test('untouched scene runs to timeout with losses and accepts no further mutations',()=>{
 const s=tick(start(),100);
 assert.equal(s.phase,'fail');assert.equal(s.t,75);
 assert.ok(s.lost>0&&s.missed>0);
 assert.equal(cmd(s,'cool'),s);assert.deepEqual(cmd(s,'reset'),fresh());
});
test('audit reads distinguish app users from operations, and replay has no leftover state',()=>{
 const s=tick(start(),20);
 assert.match(inspect(s,'app').join('\n'),/閲覧担当.*70℃/);
 assert.match(inspect(s,'ops').join('\n'),/解除期限.*運用当番/);
 assert.match(inspect(s,'ops').join('\n'),/自動設定.*70℃/);
 const reset=cmd(s,'start');
 assert.equal(reset.log.length,1);assert.equal(reset.sample.t,0);assert.equal(reset.score,100);
 assert.equal(s.t,20);assert.equal(s.target,70);
});

test('an on-device 4℃ reset is overwritten if still connected, and traces share the event ID', async ()=>{
 const {latestWrite,inspect}=await import('./web/engine.js');
 const local=cmd(start(),'local-cool');
 assert.equal(local.target,4);
 assert.equal(local.appTarget,70);
 const repeat=tick(local,9);
 assert.equal(repeat.target,70);
 const event=latestWrite(repeat);
 assert.equal(event.id,'EVT-09');
 assert.equal(event.outcome,'冷蔵庫に反映');
 assert.ok(inspect(repeat,'app').some(row=>row.includes(event.id)));
 const contained=tick(cmd(start(),'verified','local-cool'),9);
 assert.equal(contained.target,4);
 assert.equal(contained.sample.t,9);
 assert.equal(latestWrite(contained).outcome,'冷蔵庫で拒否');
 const prevented=tick(cmd(start(),'local-cool','app-fix'),9);
 assert.equal(prevented.target,4);
 assert.equal(latestWrite(prevented).outcome,'AWSで拒否');
});

test('local reset alone is temporary, while verification cannot silently reset the appliance',()=>{
 const attempted=tick(cmd(start(),'local-cool'),9);
 assert.equal(attempted.target,70);
 assert.equal(attempted.verified,false);
 const cloudFixed=cmd(attempted,'app-fix','ops-fix','check');
 assert.equal(cloudFixed.target,70);
 assert.match(cloudFixed.incident.title,/本体の設定を4℃/);
 const recovered=tick(cmd(cloudFixed,'local-cool'),28);
 assert.equal(cmd(recovered,'check').verified,true);
 assert.equal(recovered.target,4);
 assert.ok(recovered.checkpoints.some(x=>x.stage==='automation'&&x.boundary==='cloud'));
 assert.ok(recovered.checkpoints.some(x=>x.stage==='ingress'&&x.boundary==='cloud'));
});

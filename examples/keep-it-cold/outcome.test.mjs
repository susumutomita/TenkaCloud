import assert from 'node:assert/strict';
import test from 'node:test';
import {advance,fresh,LIMIT} from './web/engine.js';
import {connectionReadout,resultShareUrl,roundSummary,secondsRemaining} from './web/outcome.js';
import {advanceGame} from './web/player.js';
const tick=(s,n)=>{for(let i=0;i<n;i++){s=advance(s,'tick');}return s;};
const play=(...steps)=>steps.reduce(advance,fresh());

test('clock runs for 3:00 and stops at zero',()=>{
 assert.equal(secondsRemaining(0),180);
 assert.equal(secondsRemaining(99),2);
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

test('the fictional gratin punchline requires recorded gratin loss in a failed browser round',()=>{
 let s=advanceGame(fresh(),'start');
 for(let i=0;i<LIMIT;i++)s=advanceGame(s,'tick');
 assert.ok(s.food.gratin.lost > 0);
 assert.match(roundSummary(s).message,/グラタンだけは、こんがりしてうまかった/);
 assert.doesNotMatch(roundSummary({...s,food:{...s.food,gratin:{...s.food.gratin,lost:0}}}).message,/グラタン/);
 assert.doesNotMatch(roundSummary({...s,phase:'win'}).message,/グラタン/);
 assert.doesNotMatch(roundSummary(tick(play('start'),75)).message,/グラタン/);
});

test('X share offers only a fixed game URL and public result copy after finishing',()=>{
 assert.equal(resultShareUrl(fresh(),100),null);
 const u=new URL(resultShareUrl({phase:'win',t:37,trace:['not shared']},80));
 assert.equal(u.origin+u.pathname,'https://x.com/intent/tweet');
 assert.equal(u.searchParams.get('url'),'https://tenkacloud.com/keep-it-cold/?lang=ja');
 assert.match(u.searchParams.get('text'),/80点｜クリアタイム 1分06秒/);
 assert.doesNotMatch(u.href,/not.shared/);
 const failed=new URL(resultShareUrl({phase:'fail'},0));
 assert.match(failed.searchParams.get('text'),/0点.*次は間に合わせたい/);
 assert.doesNotMatch(failed.searchParams.get('text'),/クリアタイム/);
});

test('clear time comes from the completed run, not the remaining clock',()=>{
 const s={...fresh(),t:37,phase:'win',score:80};
 assert.equal(roundSummary(s).clearTime,'1分06秒');
 assert.equal(roundSummary({...s,t:0}).clearTime,'0分00秒');
 assert.equal(roundSummary({...s,phase:'fail'}).clearTime,null);
});

test('both modes identify access key revocation from their own state', () => {
 const s = {...fresh(), phase:'win', twoRounds:true, exposedKeyDisabled:true, opsPolicy:'scoped'};
 assert.deepEqual(roundSummary({...s, practice:true}).checks[2], ['流出したIAMアクセスキーを無効化した', true]);
 assert.deepEqual(roundSummary(s).checks[2], ['流出したIAMアクセスキーを無効化した', true]);
 assert.equal(roundSummary({...s, practice:true, opsPolicy:'exception'}).checks[2][1], false);
});

test('a cold practice timeout with cancelled orders but no discarded food is not spoilage', () => {
 const s = {...fresh(), t:LIMIT, phase:'fail', twoRounds:true, practice:true, temp:4, freezer:-18, target:4, missed:15, lost:0};
 const summary = roundSummary(s);
 assert.match(summary.message, /冷蔵庫は冷えています/);
 assert.doesNotMatch(summary.message, /グラタン|食材が足り/);
 assert.equal(summary.checks.at(-1)[1], true);
 assert.equal(summary.practiceUnchecked, true);
 assert.equal(roundSummary({...s, practiceEvidenceChecked:true}).practiceUnchecked, false);
});

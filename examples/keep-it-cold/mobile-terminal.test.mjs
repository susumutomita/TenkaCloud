import test from 'node:test';
import assert from 'node:assert/strict';
import { completions, inquiry } from './web/lab-workflow.js';
test('terminal suggestions are limited to matching read-only commands', () => {
 assert.deepEqual(completions('au'),['audit app','audit ops']);
 assert.deepEqual(completions(' AUDIT   o'),['audit ops']);
 assert.deepEqual(completions('audit ops'),[]);
 assert.deepEqual(completions('logs;'),[]);
 assert.deepEqual(completions(''),[]);
 for(const prefix of ['l','s','a','h','c']) assert.ok(completions(prefix).every(inquiry));
});

test('shell-style investigation can list and open the two synthetic log files, not unspecified paths',()=>{
 assert.equal(inquiry('ls /var/log/fridge/'),'files');
 assert.equal(inquiry('ｌｓ'),'root');
 assert.equal(inquiry('cat /var/log/fridge/app.log'),'app');
 assert.equal(inquiry('cat /var/log/fridge/changes.log'),'ops');
 assert.equal(inquiry('cat /etc/passwd'),null);
 assert.equal(inquiry('cat /var/log/fridge/app.log; ls'),null);
 assert.equal(inquiry('curl https://example.com'),null);
});

test('cooling command matches only the single simulated 4 degree action',()=>{
 assert.equal(inquiry('fridge cool 4'),'cool');
 for(const invalid of ['fridge cool 70','fridge cool 4; ls','fridge cool 4 extra'])assert.equal(inquiry(invalid),null);
 assert.deepEqual(completions('fri'),['fridge cool 4']);
});

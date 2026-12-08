import test from 'node:test';
import assert from 'node:assert/strict';
import {advance, fresh} from './web/engine.js';
import {kitchenView} from './web/kitchen.js';
const tick=(s,n)=>Array.from({length:n}).reduce(v=>advance(v,'tick'),s);
test('losses progress from melting ice to premium tuna and then chocolate without heating to 70°C',()=>{
 const start=advance(fresh(),'start');
 assert.equal(start.target,70);assert.equal(start.temp,4.7);assert.equal(start.freezer,-18);
 let s=start;const order=[];
 for(let t=0;t<35;t++){
  s=tick(s,1);
  for(const food of kitchenView(s).foods)if(food.lost&&!order.includes(food.id))order.push(food.id);
 }
 assert.deepEqual(order,['ice','tuna','choc']);assert.ok(s.temp<33&&s.freezer<33);
 assert.equal(kitchenView(s).supplier,true);
 const saved=tick(advance(advance(start,'verified'),'local-cool'),35);
 assert.equal(saved.lost,0);assert.equal(saved.sample.t,35);
});
test('cancelled orders distinguish a shortage from a blacked-out kitchen',()=>{
 const start=advance(fresh(),'start');
 const shortage=tick({...start,stock:0,temp:4,target:4,appPolicy:'restricted'},16);
 assert.match(kitchenView(shortage).blocked,/食材が足りず/);
 assert.equal(kitchenView(shortage).missed,1);
 const outage=tick(advance(advance(start,'offline'),'local-cool'),16);
 assert.match(kitchenView(outage).blocked,/温度を確認できず/);
 assert.equal(kitchenView(outage).wasted,0);
});

test('a food loss alone does not create social backlash; repeat cancellations escalate',async()=>{
 const {serviceUpdates}=await import('./web/kitchen.js');
 assert.deepEqual(serviceUpdates(fresh()),[]);
 const stockLoss={...fresh(),lost:3};
 assert.deepEqual(serviceUpdates(stockLoss).map(x=>x.who),['厨房']);
 const first={...stockLoss,missed:3};
 assert.match(serviceUpdates(first).at(-1).who,/お客様/);
 const repeated={...first,missed:6};
 assert.match(serviceUpdates(repeated).at(-1).who,/拡散/);
 const severe={...repeated,missed:9,target:4};
 assert.equal(serviceUpdates(severe).at(-1).who,'店長');
 assert.equal(serviceUpdates(severe).length,4);
});

test('business loss sums discarded food cost and cancelled contribution, not revenue',async()=>{
 const {lunchLoss}=await import('./web/kitchen.js');
 assert.deepEqual(lunchLoss(fresh()),{disposal:0,cancelledMargin:0,total:0});
 const state=fresh();
 state.food.tuna.lost=3;state.food.ice.lost=3;state.missed=3;
 assert.deepEqual(lunchLoss(state),{disposal:9750,cancelledMargin:7500,total:17250});
});

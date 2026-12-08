import test from 'node:test';
import assert from 'node:assert/strict';
import {fresh} from './web/engine.js';
import {packetOutcome,packetColor} from './web/world.js';
test('only unapproved packets turn into blocked packets under verified mode',()=>{
  assert.deepEqual(['attack','normal'].map(k=>packetOutcome('verified',k)),['blocked','normal']);
});
test('disconnect stops both packet types; open carries both',()=>{
  assert.deepEqual(['attack','normal'].map(k=>packetOutcome('offline',k)),['blocked','blocked']);
  assert.deepEqual(['attack','normal'].map(k=>packetOutcome('open',k)),['attack','normal']);
  assert.equal(new Set(['attack','normal','blocked'].map(packetColor)).size,3);
});
test('the scene actually draws fridge faces and runs motion for pass and block states', async()=>{
  const {mountWorld}=await import('./web/world.js');
  const callbacks=[];
  const old={dpr:globalThis.devicePixelRatio,observer:globalThis.ResizeObserver,raf:globalThis.requestAnimationFrame};
  globalThis.devicePixelRatio=1;
  globalThis.ResizeObserver=class{observe(){return undefined;}};
  globalThis.requestAnimationFrame=cb=>callbacks.push(cb);
  function canvas(){
    const ctx={paints:[],labels:[],createLinearGradient:()=>({addColorStop(){return undefined;}}),createRadialGradient:()=>({addColorStop(){return undefined;}})};
    for(const k of ['setTransform','beginPath','moveTo','lineTo','closePath','arc','fill','save','restore','translate','rotate','clearRect'])ctx[k]=()=>undefined;
    ctx.stroke=()=>ctx.paints.push(ctx.strokeStyle);ctx.fillRect=()=>ctx.paints.push(ctx.fillStyle);ctx.fillText=t=>ctx.labels.push(t);
    return {ctx,getContext:()=>ctx,getBoundingClientRect:()=>({width:1280,height:720})};
  }
  try{
    const w=canvas(), f=canvas();let state={phase:'running',target:18,mode:'open'};
    mountWorld(w,f,()=>state);callbacks.shift()(40);
    assert.ok(w.ctx.labels.includes('18°C'));assert.ok(f.ctx.paints.includes('#ff6273'));assert.ok(f.ctx.paints.includes('#58edff'));
    f.ctx.paints.length=0;state={...state,mode:'verified',target:4};callbacks.shift()(90);
    assert.ok(w.ctx.labels.includes('4°C'));assert.ok(f.ctx.paints.includes('#ffd166'));assert.ok(f.ctx.paints.includes('#58edff'));assert.ok(!f.ctx.paints.includes('#ff6273'));
    callbacks.length=0;
    const model=canvas(), effect=canvas();
    let cooling=fresh();
    mountWorld(model,effect,()=>cooling,{compact:true});
    callbacks.shift()(40);
    assert.ok(model.ctx.labels.includes('🍨')&&model.ctx.labels.includes('🍣'));
    assert.ok(!model.ctx.labels.includes('×'));
    cooling={...cooling,target:4,temp:13,freezer:-9,food:{...cooling.food,ice:{...cooling.food.ice,stock:6,lost:3}}};
    callbacks.shift()(135);
    assert.ok(model.ctx.paints.includes('#ffc39a'));
    assert.ok(model.ctx.labels.includes('×'));

  }finally{
    globalThis.devicePixelRatio=old.dpr;globalThis.ResizeObserver=old.observer;globalThis.requestAnimationFrame=old.raf;
  }
});

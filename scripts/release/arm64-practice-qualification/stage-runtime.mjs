import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {writeFileSync,readFileSync,mkdirSync,cpSync,copyFileSync,statSync} from 'node:fs';
import {resolve,dirname,join} from 'node:path';
import {pathToFileURL} from 'node:url';
// Put the exact files of one build behind the real Pages layout, then read them
// back through the participant's own loader. Nothing here approves a release.
const [prod, supplemental, incoming, disk, diskReceipt, destination] = process.argv.slice(2).map(p=>resolve(p));
const course=join(prod,'examples/keep-it-cold');
const practice=join(course,'practice');
const scripts=join(prod,'scripts/landing');
const {packArm64PracticePayload}=await import(pathToFileURL(join(scripts,'pack-arm64-practice-payload.mjs')));
const {requiredArm64PagesFiles,addArm64IsolationHeaders}=await import(pathToFileURL(join(scripts,'stage-arm64-pages-release.mjs')));
const {loadArm64PracticePayload}=await import(pathToFileURL(join(practice,'arm64-practice-payload.mjs')));
const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
const read=file=>readFileSync(file);
const inputs={
  simulator:join(incoming,'simulator'),
  'console-op':join(incoming,'console-op'),
  'guest-seed':join(incoming,'guest-seed'),
  'starter-controller.py':join(practice,'guest/seed/controller.py'),
  'zip-arm64':join(incoming,'zip-arm64'),
  'arm64-practice-aws-config':join(practice,'arm64-practice-aws-config'),
  'arm64-provision-repair-profile.sh':join(practice,'arm64-provision-repair-profile.sh'),
};
for(const file of ['simulator','console-op','guest-seed','zip-arm64']){
  const elf=read(inputs[file]);
  assert.equal(elf.toString('hex',0,6),'7f454c460201');
  assert.equal(elf.readUInt16LE(18),183);
}
const trusted=Object.fromEntries(Object.entries(inputs).map(([k,path])=>[k,{path,sha256:hash(read(path))}]));
const game=join(destination,'keep-it-cold');
const selector='practice/arm64-e2e-proof/';
const runtime=join(game,selector);
mkdirSync(destination);
cpSync(join(course,'web'),game,{recursive:true});
mkdirSync(dirname(runtime),{recursive:true});
const pin=await packArm64PracticePayload(trusted,runtime);
writeFileSync(join(runtime,'runtime-pin.mjs'),'export const manifestPin = '+JSON.stringify(pin)+';\n');
const origin=path=>{
 if(path==='arm64-practice.mjs')return join(scripts,'arm64-practice-release-entry.mjs');
 return join(/^(?:arm64-|parity\.|shared-mounts\.|recovery-)/.test(path)?practice:supplemental,path);
};
for(const path of requiredArm64PagesFiles.filter(x=>x.startsWith('runtime/')).map(x=>x.slice('runtime/'.length))){
 if(path==='arm64-assets.json'||path==='runtime-pin.mjs')continue;
 const from=origin(path);
 const to=join(runtime,path);mkdirSync(dirname(to),{recursive:true});copyFileSync(from,to);
 assert.ok(statSync(to).size>0&&statSync(to).size<=25*1024*1024,path);
}
const diskMeta=JSON.parse(read(join(disk,'arm64-disk-manifest.json')));
const receipt=JSON.parse(read(diskReceipt));
assert.equal(receipt.kind,"qa-only-debian-awscli-arm64");
assert.equal(receipt.twoIndependentBuildsMatch,true);
assert.equal(diskMeta.byteLength,receipt.bytes);
const whole=createHash('sha256');let size=0;
for (const id of diskMeta.hashes){
 assert.match(id,/^[a-f0-9]{64}$/);
 const bytes=read(join(disk,'arm64-parts',id+'.part'));
 assert.equal(hash(bytes),id);whole.update(bytes);size+=bytes.byteLength;
}
assert.equal(size,receipt.bytes);assert.equal(whole.digest('hex'),receipt.sha256);
cpSync(join(disk,'arm64-parts'),join(game,'arm64-parts'),{recursive:true});
copyFileSync(join(disk,'arm64-disk-manifest.json'),join(game,'arm64-disk-manifest.json'));
copyFileSync(join(prod,'landing/_routes.json'),join(destination,'_routes.json'));
copyFileSync(join(prod,'packages/web-kit/src/brand/brand.css'),join(game,'brand.css'));
writeFileSync(join(destination,'_headers'),addArm64IsolationHeaders(''));
writeFileSync(join(game,'practice-config.js'),'export const practiceHref = "./'+selector+'";\nexport const practiceEntry = "arm64-practice.mjs";\n');
globalThis.location=new URL('https://fixture.invalid/keep-it-cold/');
const payload=await loadArm64PracticePayload(new URL(selector+'arm64-assets.json',location),pin,{fetchAsset:async url=>{
 assert.equal(url.origin,location.origin);
 return new Response(read(join(destination,url.pathname)));
}});
for(const [k,v]of Object.entries(trusted))assert.equal(hash(payload[k]),v.sha256);
console.log('Payload and disk read back through the participant loader.');

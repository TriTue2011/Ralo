'use strict';
const {test}=require('node:test'), assert=require('node:assert/strict');
const fs=require('node:fs'), path=require('node:path'), {spawnSync}=require('node:child_process');
test('G: production reaction builder emits 26 bytes, default count and nonnegative cursor',()=>{
 const root=path.resolve(__dirname,'..'), source=fs.readFileSync(path.join(root,'src/mobile/timeline.rs'),'utf8');
 const builder=source.slice(source.indexOf('pub fn build_reactions_list_params('),source.indexOf('pub fn build_react_params('));
 // Regression fixture for the current layout, NOT an independently captured ZolaKit packet.
 const dir=fs.mkdtempSync(path.join(root,'.reaction-bytes-'));
 try {
  fs.writeFileSync(path.join(dir,'main.rs'),builder+`fn main() {
   for (count, cursor) in [(100,555),(0,-1)] {
    println!("{}", build_reactions_list_params(20964017079, count, cursor).iter().map(|b|format!("{b:02x}")).collect::<String>());
   }
  }`);
  const compile=spawnSync('rustc',['--edition=2024',path.join(dir,'main.rs'),'-o',path.join(dir,'bytes')],{encoding:'utf8'});
  assert.equal(compile.status,0,compile.stderr);
  const run=spawnSync(path.join(dir,'bytes'),[],{encoding:'utf8'}); assert.equal(run.status,0,run.stderr);
  const fixture=cursor=>{const b=Buffer.alloc(26);b.writeBigInt64LE(20964017079n,2);b.writeInt32LE(100,10);b.writeInt32LE(6,14);b.writeBigInt64LE(BigInt(cursor),18);return b.toString('hex');};
  assert.deepEqual(run.stdout.trim().split('\n'),[fixture(555),fixture(0)]);
 } finally {fs.rmSync(dir,{recursive:true,force:true});}
});

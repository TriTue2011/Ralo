'use strict';
const {test} = require('node:test'), assert = require('node:assert/strict');
const fs = require('node:fs'), vm = require('node:vm');
const src = fs.readFileSync('static/zalo/timeline.js', 'utf8');
function setup(dark = false) {
  const h = (tag, attrs, ...children) => ({tag, attrs, children: children.flat(Infinity).filter(x => x != null), replaceChildren(...kids) {this.children = kids;}, focus(){}, remove(){}, pause(){}, removeAttribute(){}, load(){}});
  const ctx = {h, URL, state:{status:{}}, Number, document:{documentElement:{}, body:{append(n){ctx.viewer=n;}}, addEventListener(t,fn){ctx.key=fn;}, removeEventListener(){}}, getComputedStyle:() => ({colorScheme:dark?'dark':'light'}),
    timelineImgUrl:u => /^https:\/\//.test(u || '') ? '/api/timeline/image?url='+encodeURIComponent(u) : '',
    safeExternalHttpsUrl:u => /^https:\/\//.test(u || '') ? u : '',
    argbToCss:v => v == null ? '' : '#'+(Number(v)>>>0).toString(16).padStart(8,'0').slice(2),
    tnIcon:() => h('span', {class:'tn-ic'}),
    textColorCss:v => Number(v) === -1 ? '#ffffff' : (v == null ? '' : '#'+(Number(v)>>>0).toString(16).padStart(8,'0').slice(2)),
    postIdOf:p => String(p.fid), postAuthorUid:()=>'2', postAuthorName:()=> 'Bạn', postAuthorAvatar:()=>'', formatTime:()=>'', postPrivacyLabel:()=>'', postFtype:p=>p.ftype,
    catalogItem:()=>null, catalogStyle:()=>'',
    makeAvatar:()=>null, openPostModal:()=>{}, toggleReact:()=>{}, deletePost:()=>{}};
  vm.createContext(ctx);
  vm.runInContext(src.slice(src.indexOf('function renderPhotoGrid('),src.indexOf('\nfunction renderLoggedInView')),ctx);
  return ctx;
}
function nodes(n) {return typeof n === 'object' && n ? [n,...(n.children||[]).flatMap(nodes)] : [];}
function find(n,c) {return nodes(n).find(n=>(n.attrs.class||'').split(' ').includes(c));}
function text(n) {return typeof n==='string' ? n : (n && n.children || []).map(text).join('');}
const img = 'https://photo.zadn.vn/a.jpg';
test('ftype 1: màu/tỉ lệ thật, mã lạ không bịa phông; chữ thường',()=>{
 const c=setup(), a=c.renderPostCard({ftype:1,caption:'Chỉ chữ',typofeed:15714,typofeed_info:{align:1,bg_color:-16557194,ratio:0.85,text_color:-1,typo_type:12}});
 assert.match(find(a,'tl-typofeed').attrs.style,/aspect-ratio:0.85/);
 assert.match(find(a,'tl-typofeed').attrs.style,/color:#ffffff/);
 assert.ok(find(c.renderPostCard({ftype:1,caption:'Thường',typofeed:0}),'tl-caption'));
 assert.ok(find(c.renderPostCard({ftype:7,caption:'Mãi bên nhau',typofeed:204737}),'tn-styled-text'));
 assert.doesNotMatch(JSON.stringify(a),/font-family/);
});
test('ftype 2: ảnh + nhạc + vị trí + với tên',()=>{
 const a=setup().renderPostCard({ftype:2,caption:'Test',typofeed:204732,photos:[{origin:img}],song:{name:'Tên bài'},location:{desc:'Cà phê Highlands'},tags:[{name:'Bot Thử'}]});
 assert.ok(find(a,'tl-photo')); assert.match(text(a),/♪ Tên bài/); assert.match(text(a),/với Bot Thử · tại Cà phê Highlands/);
 assert.equal(find(a,'tl-typofeed'),undefined);
});
test('ftype 3: feed lưới vuông, detail giữ mosaic',()=>{
 for(const detail of [false,true]) {
 const a=setup().renderPostCard({ftype:3,photos:[{origin:img,layout:{left:0,top:0,right:60,bottom:100}},{origin:img,layout:{left:60,top:0,right:100,bottom:100}}]},detail);
 if(detail) {assert.match(find(a,'tn-mosaic').attrs.style,/100\/100/); assert.match(nodes(a).filter(n=>n.attrs.class==='tn-photo-tile')[0].attrs.style,/width:60%/);} else assert.equal(find(a,'tn-mosaic'),undefined);
 }
});
test('ftype 7: ảnh lớn, tên miền, tiêu đề, nguồn; URL độc bị chặn',()=>{
 const a=setup().renderPostCard({ftype:7,link:{href:'https://youtube.com/x',title:'Tiêu đề',source:'YouTube',image:img}});
 assert.ok(find(a,'tl-link-thumb')); assert.match(text(a),/youtube.comTiêu đềYouTube/);
 const bad=setup().renderPostCard({ftype:7,link:{href:'javascript:alert(1)',image:'javascript:bad'}});
 assert.equal(nodes(bad).some(n=>n.tag==='a'),false); assert.equal(find(bad,'tl-link-thumb'),undefined);
});
test('ftype 17: nút phát mở nền đen, luôn ưu tiên origin mp4',()=>{
 for (const native of [false,true]) {
 const c=setup(); let player;
 const old=c.h; c.h=(tag,...args)=> {const n=old(tag,...args); if(tag==='video') {player=n;n.canPlayType=()=>native?'maybe':'';n.play=()=>Promise.resolve();} return n;};
 const a=c.renderPostCard({ftype:17,caption:'Video',video:{origin:'https://video.zadn.vn/v.mp4',hls:'https://video.zadn.vn/v.m3u8',thumb:img}});
 find(a,'tn-video-play').attrs.onclick(); assert.equal(player.src,'https://video.zadn.vn/v.mp4'); assert.ok(find(c.viewer,'tn-media-viewer')); assert.equal(player.attrs.referrerpolicy,'no-referrer');
 }
});
test('ftype 23: theme decor và content_dm khi tối, items giữ layout',()=>{
 for(const dark of [false,true]) {
 const a=setup(dark).renderPostCard({ftype:23,album:{title:'Album',theme:{decor_item:{bg_color:-1,image_url:img},content:{title_color:-16777216},content_dm:{title_color:-1}}},items:[{content:{origin:img},layout:{left:0,top:0,right:1,bottom:1}}]});
 assert.ok(find(a,'tn-album')); assert.ok(find(a,'tn-album-decor')); assert.ok(find(a,'tl-photo'));
 assert.equal(nodes(a).find(n=>n.tag==='strong').attrs.style,'color:'+(dark?'#ffffff':'#000000'));
 }
});

test('E HLS only: native player or HTTPS external fallback; unsafe URL disabled',()=>{
 for(const native of [true,false]) {
  const c=setup(); let player; const old=c.h; c.h=(tag,...args)=>{const n=old(tag,...args);if(tag==='video'){player=n;n.canPlayType=()=>native?'maybe':'';n.play=()=>Promise.resolve();}return n;};
  const a=c.renderPostCard({ftype:17,video:{hls:'https://video.zadn.vn/v.m3u8'}}); find(a,'tn-video-play').attrs.onclick();
  assert.equal(player.src,native?'https://video.zadn.vn/v.m3u8':undefined);
  const link=nodes(c.viewer).find(n=>n.tag==='a'); assert.equal(link.attrs.referrerpolicy,'no-referrer'); assert.equal(link.attrs.target,'_blank');
 }
 assert.equal(find(setup().renderPostCard({ftype:17,video:{origin:'javascript:bad'}}),'tn-video-play').attrs.disabled,true);
});
test('F/G: 1/2/3/4/17 photos, fourth +13, correct viewer index and arrows/swipe',()=>{
 for(const count of [1,2,3,4,17]) {
  const c=setup(), photos=Array.from({length:count},(_,i)=>({origin:img+'?i='+i}));
  for(const detail of [false,true]) {
   const grid=c.renderPhotoGrid({photos},detail), tiles=nodes(grid).filter(n=>n.attrs.class==='tn-photo-tile');
   assert.equal(tiles.length,detail?count:Math.min(4,count));
   assert.equal(find(grid,'tn-photo-more')?.children[0],!detail&&count>4?'+'+(count-4):undefined);
   const index=Math.min(3,count-1); tiles[index].attrs.onclick();
   // Dải ảnh đủ mọi ảnh theo thứ tự; chấm «on» chỉ ảnh đang xem; không quay vòng (như app).
   const slides=find(c.viewer,'tn-mv-track').children;
   assert.equal(slides.length,count);
   slides.forEach((sl,i)=>assert.equal(sl.children[0].attrs.src,'/api/timeline/image?url='+encodeURIComponent(img+'?i='+i)));
   const cur=()=>find(c.viewer,'tn-mv-dots').children.findIndex(d=>d.attrs.class==='on');
   assert.equal(cur(),index);
   c.key({key:'ArrowRight',preventDefault(){}});
   assert.equal(cur(),Math.min(count-1,index+1));
   const stage=find(c.viewer,'tn-media-stage'), before=cur();
   stage.attrs.onpointerdown({clientX:300,pointerId:1});stage.attrs.onpointermove({clientX:100});stage.attrs.onpointerup({});
   assert.equal(cur(),count>1?Math.min(count-1,before+1):before);
   c.key({key:'ArrowLeft',preventDefault(){}});
   assert.equal(cur(),Math.max(0,(count>1?Math.min(count-1,before+1):before)-1));
  }
 }
});

test('ftype 1: typofeed 15709 với typofeed_info null tra catalogItem + catalogStyle',()=>{
 const styleEl={id:'',children:[],textContent:'',setAttribute(k,v){if(k==='id')this.id=v;}};
 const head={children:[],querySelector(s){return s==='#ralo-typo-fonts'&&styleEl.id==='ralo-typo-fonts'?styleEl:null;},appendChild(el){this.children.push(el);}};
 const c=setup();
 c.withAcct=u=>u+(u.includes('?')?'&':'?')+'account=1001';
 c.document.head=head;
 c.document.createElement=()=>styleEl;
 c.document.getElementById=id=>id==='ralo-typo-fonts'&&styleEl.id==='ralo-typo-fonts'?styleEl:null;
 c.state.typoCatalog=[{
  id:15709, version:2,
  preview:'https://zalo-api.zadn.vn/preview_15709.jpg',
  bg_url:'https://zalo-api.zadn.vn/bg_15709.jpg',
  font_url:'/api/timeline/typo_font/15709/2',
  color:-1, ratio:0.75, align:2,
  size:18, line_height:24, max_size:26, max_line_height:34
 }];
 vm.runInContext(src.slice(src.indexOf('function ingressPrefix('),src.indexOf('\nfunction timelineImgUrl(')),c);

 const shortPost=c.renderPostCard({fid:1,ftype:1,caption:'Ngắn',typofeed:15709,typofeed_info:null});
 const shortNode=find(shortPost,'tl-typofeed');
 assert.ok(shortNode.attrs.class.includes('tn-typo-img'));
 assert.match(shortNode.attrs.style,/bg_15709\.jpg/);
 assert.doesNotMatch(shortNode.attrs.style,/preview_15709\.jpg/);
 assert.match(shortNode.attrs.style,/font-family:"ralo-typo-15709-v2",Roboto,system-ui,-apple-system,"Segoe UI",sans-serif/);
 assert.doesNotMatch(shortNode.attrs.style,/font-family:[^;]*\b(?:inherit|initial|unset|revert)\b/);
 assert.match(shortNode.attrs.style,/aspect-ratio:0\.75/);
 assert.match(shortNode.attrs.style,/color:#ffffff/);
 assert.match(shortNode.attrs.style,/text-align:right/);
 assert.match(shortNode.attrs.style,/font-size:26px/);
 assert.match(shortNode.attrs.style,/line-height:34px/);
 assert.match(styleEl.textContent,/@font-face\{font-family:"ralo-typo-15709-v2";src:url\("\/api\/timeline\/typo_font\/15709\/2\?account=1001"\);font-display:swap;\}/);

 const longPost=c.renderPostCard({fid:2,ftype:1,caption:'x'.repeat(101),typofeed:15709,typofeed_info:null});
 const longNode=find(longPost,'tl-typofeed');
 assert.match(longNode.attrs.style,/font-size:18px/);
 assert.match(longNode.attrs.style,/line-height:24px/);
});

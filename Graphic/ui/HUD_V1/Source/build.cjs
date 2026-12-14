const fs=require('fs'),{createCanvas,loadImage}=require('@napi-rs/canvas')
process.chdir(__dirname+'/..')
const sprites={},assets={},frames={}
function make(name,w,h,slice,draw){
 let c=createCanvas(w,h),g=c.getContext('2d');draw(g,w,h)
 let id='hud_'+name,file='PNG/'+id+'.png'
 fs.writeFileSync(file,c.toBuffer('image/png'))
 sprites[name]=c;assets[id]={file,width:w,height:h,sliceLTRB:slice}
}
function gradient(g,h,colors){
 let gr=g.createLinearGradient(0,0,0,h)
 colors.forEach((c,i)=>gr.addColorStop(i/(colors.length-1),c));return gr
}
function box(g,x,y,w,h,r,color){
 g.fillStyle=color
 for(let j=0;j<h;j++){let d=Math.max(0,r-Math.min(j,h-j-1));g.fillRect(x+d,y+j,w-2*d,1)}
}
const steel=['#101a24','#84989f','#425667','#1b2937','#324b5a','#223544','#152532']
const ivory=['#101b28','#8296a0','#374856','#615b4b','#fff6dc','#f1e3c8','#d4c3a8']
function panel(g,w,h,colors,stud=false){
 colors.slice(0,4).forEach((c,i)=>box(g,i,i,w-i*2,h-i*2,Math.max(1,4-i),c))
 box(g,4,4,w-8,h-8,1,gradient(g,h,colors.slice(4)))
 box(g,5,4,w-10,1,0,'#ffffff85');box(g,5,h-5,w-10,1,0,'#10132040')
 if(stud)for(let x of [5,w-7])for(let y of [5,h-7]){
 box(g,x-1,y-1,4,4,1,'#22303b');box(g,x,y,2,2,0,'#7c949e');box(g,x,y,1,1,0,'#f6f4df')}
}
const inset=[9,9,9,9]
for(const [n,col] of [['dark',steel],['cream',ivory]]){
 make(n,96,42,inset,(g,w,h)=>panel(g,w,h,col,true))
 for(const [state,a] of Object.entries({normal:col,hover:[...col.slice(0,3),'#d49b45',...(n=='dark'?['#537486','#325267','#21384b']:['#fffdeb','#ffedbc','#e6c88a'])],pressed:[...col.slice(0,4),...col.slice(4).reverse()],disabled:['#1c2833','#566771','#384550','#313b44','#879399','#738087','#606d76']}))
 make(n+'_'+state,64,32,inset,(g,w,h)=>panel(g,w,h,a,n=='cream'))
}
for(let [n,c] of [['rail',['#435e6e','#253e4e','#192c39']],['chat',['#698493','#516e7c','#405d6b']]]){
 make(n,48,40,[2,4,2,4],(g,w,h)=>{
 box(g,0,0,w,h,0,gradient(g,h,c));['#0c1823','#afbfc1','#78909b'].forEach((x,i)=>box(g,0,i,w,1,0,x))
 box(g,0,h-2,w,1,0,'#52707b');box(g,0,h-1,w,1,0,'#0d1b25')})
}
make('input',80,26,[5,5,5,5],(g,w,h)=>['#95aab1','#0d1721','#72634e','#faefd9'].forEach((x,i)=>box(g,i,i,w-2*i,h-2*i,3-i,x)))
make('track',104,18,[6,6,6,6],(g,w,h)=>['#0c151e','#c4c5b7','#596a70','#080f16','#172533'].forEach((x,i)=>box(g,i,i,w-2*i,h-2*i,Math.max(0,3-i),x)))
for(let [n,light,mid,low] of [['hp','#ff9687','#ee3e3c','#9c1921'],['mp','#81deff','#168af0','#1546a6'],['sta','#b4fb74','#73c732','#338321'],['exp','#ffe391','#ffad21','#c47917'],['empty','#4a6172','#354b5b','#243847'],['trail','#fef8d5','#ffa96f','#c27042']]){
 make(n,24,10,[2,3,2,2],(g,w,h)=>{
 box(g,0,0,w,h,1,gradient(g,h,[light,mid,mid,low]));box(g,1,1,w-2,1,0,'#ffffff44')
 box(g,w-1,1,1,h-2,0,'#12192255')})
}
for(let [name,shape] of [['down',[[0,0],[10,0],[5,6]]],['minus',[[0,1],[10,1],[10,4],[0,4]]]])
 make(name,10,6,undefined,g=>{g.fillStyle=name=='down'?'#233b4d':'#fff2d7';g.beginPath();shape.forEach(([x,y])=>g.lineTo(x,y));g.fill()})
make('log',48,32,[4,4,4,4],(g,w,h)=>box(g,0,0,w,h,3,'#09131dc2'))
make('key',32,32,[6,6,6,6],(g,w,h)=>panel(g,w,h,ivory))
;(async()=>{
 const src=await loadImage('Source/icons.png')
 ;['character','skills','inventory','equipment','settings'].forEach((n,i)=>{
 for(const size of [32,64]){
 make(n+'_'+size,size,size,undefined,(g,w,h)=>{
 g.imageSmoothingQuality='high';g.drawImage(src,(i%3)*512,Math.floor(i/3)*512,512,512,0,0,size,size)})
 }})
 const atlas=createCanvas(512,256),ag=atlas.getContext('2d');let x=3,y=3,row=0
 for(let [n,c] of Object.entries(sprites)){
 if(x+c.width+3>512){x=3;y+=row+6;row=0}
 if(y+c.height>254)throw Error('overflow '+n)
 ag.drawImage(c,x,y);frames['hud_'+n]={x,y,width:c.width,height:c.height};row=Math.max(row,c.height);x+=c.width+6}
 fs.writeFileSync('HUD.png',atlas.toBuffer('image/png'))
 const json=(file,a)=>fs.writeFileSync(file,JSON.stringify(a,null,2))
 json('HUD.atlas.json',{texture:'HUD.png',dimensions_px:[512,256],origin:'top-left',frames})
 json('HUD.assets.json',{version:2,assetCount:Object.keys(assets).length,units:'pixels',sliceOrder:'left,top,right,bottom',assets})
 console.log('count',Object.keys(assets).length,y+row)
})()

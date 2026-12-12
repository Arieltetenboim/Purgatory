const fs=require('fs'),{createCanvas,loadImage}=require('@napi-rs/canvas')
process.chdir(__dirname+'/..')
const frames=require('../HUD.atlas.json').frames,assets=require('../HUD.assets.json').assets
async function render(W,blank=false){
const a=await loadImage('HUD.png'),s=W/1280
let canvas=createCanvas(W,Math.round(156*s)),g=canvas.getContext('2d');g.scale(s,s);g.imageSmoothingEnabled=false
const layout=[]
function part(id,x,y,w,h){
 const key='hud_'+id, f=frames[key],b=assets[key].sliceLTRB
 layout.push([id,x,y,w,h])
 if(!b){g.drawImage(a,f.x,f.y,f.width,f.height,x,y,w,h);return}
 let [l,t,r,d]=b,xx=[0,l,f.width-r,f.width],yy=[0,t,f.height-d,f.height],u=[0,l,w-r,w],v=[0,t,h-d,h]
 for(let i=0;i<3;i++)for(let j=0;j<3;j++)g.drawImage(a,f.x+xx[i],f.y+yy[j],xx[i+1]-xx[i],yy[j+1]-yy[j],x+u[i],y+v[j],u[i+1]-u[i],v[j+1]-v[j])
}
let ink='#172d41',white='#fff7e6'
function label(str,x,y,size,color=white,align='left',weight=700){if(blank)return;
 g.font=weight+' '+size+'px Liberation Sans';g.textAlign=align;g.fillStyle=color;g.fillText(str,x,y)
}
part('log',0,12,395,58);label('Welcome to Channel 1.',8,29,14,white,'left',400);label('You have gained 12 EXP.',8,46,14,white,'left',400);label('You picked up a mushroom cap.',8,63,14,white,'left',400)
part('dark',1144,3,130,68)
Array.from('QWERASDF').forEach((k,i)=>{let x=1149+i%4*30,y=8+Math.floor(i/4)*30;part('key',x,y,30,30);label(k,x+15,y+20,14,ink,'center')})
part('chat',0,74,1280,34)
part('cream_normal',5,77,84,29);label('Local',22,97,15,ink);part('down',66,89,10,6)
part('input',92,79,946,25);part('dark_normal',1040,77,29,29);part('minus',1050,89,10,6)
;['character','skills','inventory','equipment','settings'].forEach((n,i)=>{let x=1084+i*38;part('dark_normal',x,75,37,33);part(n+'_32',x+3,75,32,32)})
part('rail',0,108,1280,48)
part('dark_normal',6,112,86,40);label('LV.',17,139,17);label('12',50,140,23,'#ffb638')
part('cream',95,112,163,40);label('Beginner',111,129,14,ink);label('Meshproto',111,145,16,ink)
;[['hp','HP','148/200',.74],['mp','MP','84/120',.7],['sta','STA','60/100',.6],['exp','EXP','42.00%',.42]].forEach(([id,title,count,value],index)=>{
 const x=268+index*197,y=131,w=183
 label(title,x+3,128,16);label('['+count+']',x+g.measureText(title).width+9,128,14)
 part('track',x,y,w,18)
 for(let k=0;k<2;k++){
 g.save();if(k&&blank){g.restore();continue}if(k){g.beginPath();g.rect(x+4,y+4,175*value,10);g.clip()}
 for(let i=0;i<8;i++)part(k?id:'empty',x+4+i*22,y+4,21,10);g.restore()}
})
part('cream_normal',1055,112,96,40);label('MENU',1103,138,16,ink,'center')
part('cream_normal',1154,112,120,40);label('SHORTCUT',1214,138,15,ink,'center')
fs.writeFileSync((blank?'HUD-empty-':'HUD-')+W+'.png',canvas.toBuffer('image/png'))
}
render(1280);render(1920);render(1280,true)

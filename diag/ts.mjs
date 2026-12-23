import {spawn,execFileSync} from 'node:child_process';
const [nombre,rt,ts,root,file,tope]=process.argv.slice(2);
const c=spawn(rt,[`--max-old-space-size=${process.env.LIMITE||3072}`,ts,'--useInferredProjectPerProjectRoot','--disableAutomaticTypingAcquisition','--canUseWatchEvents'],{stdio:['pipe','pipe','pipe'],env:{...process.env,ELECTRON_RUN_AS_NODE:'1'}});
let err='';c.stderr.on('data',d=>err=(err+d).slice(-6000));let n=0,ev={},listo=0,fin=0;const t0=Date.now();const s=()=>((Date.now()-t0)/1000).toFixed(0);
const q=(command,args)=>c.stdin.write(JSON.stringify({seq:++n,type:'request',command,arguments:args})+'\n');
let buf='';c.stdout.on('data',d=>{buf+=d.toString('latin1');for(const m of buf.matchAll(/"event":"(\w+)"/g)){ev[m[1]]=(ev[m[1]]||0)+1;if(m[1]==='projectLoadingFinish'&&!listo)listo=s();if(m[1]==='requestCompleted'&&!fin)fin=s();}buf=buf.slice(-20).includes('"event"')?buf.slice(-20):'';});
q('configure',{hostInfo:'vscode',preferences:{}});q('updateOpen',{openFiles:[{file:root+'/'+file,projectRootPath:root}],changedFiles:[],closedFiles:[]});q('geterr',{files:[root+'/'+file],delay:0});
let pico=0,tras=0,ult=0;for(let i=0;i<45;i++){await new Promise(r=>setTimeout(r,4500));if(c.exitCode!==null||c.signalCode){console.log('salio',c.exitCode);break;}
 const [mb,cpu]=execFileSync('powershell',['-NoProfile','-c',`$p=Get-Process -Id ${c.pid};"$([int]($p.PrivateMemorySize64/1MB)) $([int]$p.CPU)"`]).toString().trim().split(' ').map(Number);pico=Math.max(pico,mb);ult=mb;console.log(`${s()}s ${mb}MB cpu ${cpu}s`);if(fin){if(++tras>4)break;}if(mb>+tope){console.log('CORTADO');break;}}
console.log(`::notice title=${nombre}::pico ${pico} MB, 20 s despues ${ult} MB, errores listos a los ${fin||'nunca'} s, salida ${c.exitCode} ${c.signalCode||''} ${(err.match(/FATAL ERROR[^\n]*/)||[''])[0]}, vigilantes ${ev.createFileWatcher||0}`);console.log('proyecto cargado',listo,'errores',fin,'pico',pico,JSON.stringify(ev));c.kill();process.exit(0);

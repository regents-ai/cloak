// Cloak | Animated surface studies. 600 design pixels, one turn every five seconds.
// input = elapsed seconds, card index, light mode (0..1), square target width.
struct Parameters { input: vec4f, accent: vec4f }

@group(0) @binding(0) var<uniform> uniforms: Parameters;
@group(0) @binding(1) var mark: texture_2d<f32>;
@group(0) @binding(2) var linearClamp: sampler;
const TAU=6.28318530718;
const W=vec3f(1.);
@vertex fn vs(@builtin(vertex_index) i:u32) -> @builtin(position) vec4f {
  let p=array<vec2f,3>(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3));
  return vec4f(p[i],0.,1.);
}
fn hash(x:f32)->f32{
 let a=fract(x*.1031);let b=a*(a+33.33);return fract(b*(b+b));
}
fn gauss(x:f32)->f32{return exp2(-x*x);}
fn lobe(x:f32,n:f32)->f32{return pow(clamp(x,0.,1.),n);}
fn wave(a:f32)->f32{return .5+.5*cos(a);}
fn direction(a:f32)->vec2f{return vec2f(cos(a),sin(a));}
fn sdf(p:vec2f)->f32 {
 return (textureSampleLevel(mark,linearClamp,p/600.+.5,0.).r*255.-128.)*.25;
}
fn wall(p:vec2f)->vec2f{
 let u=vec2f(1.55,0.);
 return (vec2f(sdf(p+u)-sdf(p-u),sdf(p+u.yx)-sdf(p-u.yx))+
         vec2f(sdf(p+u*1.73)-sdf(p-u*1.73),sdf(p+u.yx*1.73)-sdf(p-u.yx*1.73))*.58)/6.18;
}
fn edge(d:f32)->f32{let aa=410./uniforms.input.w;return 1.-smoothstep(-aa,aa,d);}
fn dotgrid(p:vec2f,pitch:f32,r:f32)->f32{
 let q=(fract(p/pitch+.5)-.5)*pitch;
 return edge(length(q)-r);
}
// 01 · A scan front wakes up rows of traces in the substrate. The indicator is decorative.
fn silicon(p:vec2f,t:f32,L:f32)->vec3f{
 let azure=vec3f(.055,.52,1.);let ice=vec3f(.43,.95,1.);
 let d=sdf(p); let r=length(p); let g=wall(p);
 let k=dot(p,vec2f(.91,.37));let path=k+17.*sin(p.y*.017);
 let scan=1060.*(fract(t/TAU+.38)-.5);
 let power=gauss((path-scan)/65.);let slit=gauss((path-scan)/3.9);
 let base=mix(vec3f(.014,.025,.061),vec3f(.96,.981,1.),L);
 var color=base+mix(vec3f(.012,.116,.225),vec3f(-.17,-.074,-.013),L)*gauss(r/225.);
 let fade=1.-smoothstep(212.,370.,r);
 let pitch=596./53.;
 let grid=dotgrid(p,pitch,.74+.95*power);
 color+=mix(azure,vec3f(-.59,-.35,-.10),L)*grid*(.105+.25*fade+.32*power);
 // Fold four sets of circuit traces around the die.
 var a=abs(p);
 if(a.y>a.x){a=a.yx;}
 let lane=floor(a.y/pitch+.5);
 let contact=187.+pitch*floor(1.+3.*hash(lane+33.));
 let lead=length(vec2f(a.x-contact,a.y-lane*pitch));
 let line=edge(abs(a.y-lane*pitch)-.47)*smoothstep(181.,195.,a.x)*(1.-smoothstep(contact,contact+1.,a.x));
 let ring=edge(abs(lead-2.85)-.72);
 let signal=pow(wave((a.x-172.)*.062-2.*t+lane*.27),5.);
 let trace=max(line,ring)*(.21+.47*signal)+edge(lead-1.56)*signal;
 color+=mix(ice,vec3f(-.73,-.38,-.07),L)*fade*trace;
 color+=mix(azure,vec3f(-.34,-.21,-.015),L)*(.21+.42*power)*exp(-abs(d)/12.);
 color+=mix(ice,vec3f(-.27,-.10,0.),L)*(.12*power+.49*slit)*fade;
 let depth=sdf(p-vec2f(2.,9.));
 let glint=wave(.028*p.x+.019*p.y+t);
 let rail=mix(vec3f(.012,.044,.19),vec3f(.071,.34,.75),glint);
 color=mix(color,rail+ice*.21*gauss(depth/1.6),edge(depth));
 let bevel=1.-smoothstep(0.,11.,-d);
 let n=normalize(vec3f(g*bevel,1.-.77*bevel));
 let v=normalize(vec3f(direction(t-.48),.6));
 let f=dot(n,v);
 let b=wave(.014*p.x-.013*p.y+.57*sin(t)+n.x*.86+n.y*3.4);
 var face=mix(vec3f(.012,.105,.55),vec3f(.14,.70,1.),b*(.90-.28*L));
 face+=vec3f(.059,.27,.57)*(.28+.72*glint);
 face=mix(face,vec3f(.036,.10,.31),.57*bevel);
 face+=ice*bevel*(.18+.88*lobe(f,2.))+W*lobe(f,20.);
 face+=ice*gauss((d+1.25)/.91)*(.57+.33*glint);
 face+=vec3f(.057,.19,.55)*gauss((d+11.)/1.);
 face+=mix(ice,azure,L)*(.065+.085*power)*dotgrid(p,5.6,.86);
 face+=ice*(.34*power+.72*slit)+W*.42*gauss((path-scan-21.)/5.);
 face+=W*.52*lobe(wave(path*.026+2.*t+bevel*1.4),17.);
 return mix(color,face,edge(d));
}

// 02 · Seeds run outward on filaments from the original Antseed silhouette.
fn orchard(p:vec2f,t:f32,L:f32)->vec3f{
 let r=length(p);let angle=atan2(p.y,p.x);
 let d=sdf(p);let jade=vec3f(.011,.87,.62);let mint=vec3f(.42,1.,.82);
 let gold=vec3f(1.,.766,.266);
 let ink=mix(jade,vec3f(-.78,-.36,-.30),L);
 let warm=mix(gold,vec3f(-.32,-.62,-.93),L);
 let fade=1.-smoothstep(203.,382.,r);
 let breath=wave(.049*r-2.*t);
 var bg=mix(vec3f(.008,.035,.039),vec3f(.937,.994,.968),L);
 bg+=ink*(.118*gauss(r/214.)+.052*fade*breath);
 bg+=ink*dotgrid(p,596./53.,.58+.82*breath)*(.056+.172*fade);
 // Spiral current with a short bright filament and a pinprick at the leading end.
 for(var i=0;i<2;i++){
    let layer=f32(i);let dir=1.-2.*layer;
    let knots=22.+layer*14.;
    let peel=angle+dir*(.0052*r+.32*sin(.019*r-2.*t+layer)+.10*cos(4.*angle+dir*t));
    let lane=peel*knots/TAU;
    let id=fract((floor(lane+.5)+knots)/knots)*knots;
    let seed=hash(round(id)+50.*layer);
    let dx=abs(fract(lane+.5)-.5)*max(1.,r)*TAU/knots;
    let u=fract(t/TAU+seed);
    let front=4.+u*447.;
    let dy=r-front;
    let visible=(.47+.53*seed)*fade*smoothstep(42.,135.,r)*(1.-.47*layer);
    let head=length(vec2f(dx,dy));
    let tail=gauss(dx/1.03)*gauss((dy+39.)/44.)*step(dy,0.);
    let filament=gauss(dx/.69)*(.049+.154*breath);
    let dust=edge(head-(1.5+2.2*seed))+.55*gauss(head/8.)+.105*gauss(head/21.);
    let strand=mix(ink,warm,step(.65,seed));
    bg+=visible*(strand*(filament+tail*.76+dust)+mix(W,vec3f(0.),L)*gauss(head/1.7));
 }
 let glimmer=wave(-p.y*.046-2.*t);
 bg+=ink*exp(-abs(d)/14.)*(.19+.32*glimmer);
 // Compound lens over the thorax. Warm reflected light travels up the antennae.
 let v=wall(p);
 let rounded=1.-smoothstep(0.,25.,-d);
 let normal=normalize(vec3f(v*rounded,.92-.76*rounded));
 let view=normalize(vec3f(direction(t-1.95),.66));
 let shine=dot(normal,view);
 let field=.026*p.x+.014*p.y;
 let ribbon=wave(1.7+field*2.+1.64*sin(t)+normal.x*3.-normal.y);
 var shell=mix(vec3f(.008,.125,.167),vec3f(.013,.655,.484),ribbon);
 shell+=jade*.265*glimmer+mint*.34*gauss((d+2.3)/1.35);
 shell+=mix(mint,gold,wave(field+t))*(lobe(shine,3.)*.76+gauss(d/1.2)*.82);
 shell+=W*lobe(shine,20.)+.46*mint*lobe(glimmer,7.);
 shell+=gold*.43*lobe(wave(4.*field-t+normal.y*3.),13.);
 shell*=1.-.26*L;
 shell+=vec3f(.9,1.,.87)*.28*dotgrid(p,7.8,1.45);
 let antenna=step(102.,-p.y)*step(abs(p.x),86.);
 shell+=gold*antenna*gauss((p.y+164.)/12.)*(.45+.61*glimmer);
 return mix(bg,shell,edge(d));
}

// 03 · Refracted concentric waves in a violet pool, cast across an enamel inlay.
fn water(p:vec2f,t:f32)->f32{
 let u=p+vec2f(13.*sin(t+p.y*.020),11.*sin(2.*t-p.x*.023));
 let r=length(u-vec2f(29.,49.));
 return .86*sin(r*.079-3.*t+.53*sin(.034*u.x-t))+
        .54*sin(.058*length(u+vec2f(112.,64.))-2.*t)+
        .37*sin(.063*u.y+.059*u.x+t)+.21*sin(.109*u.y-.039*u.x-t);
}
fn tide(p:vec2f,t:f32,L:f32)->vec3f{
 let violet=vec3f(.43,.21,.98);let mauve=vec3f(.99,.58,.97);let opal=vec3f(.49,.91,1.);
 let ink=mix(violet,vec3f(-.52,-.68,-.12),L);
 let r=length(p);let angle=atan2(p.y,p.x);
 let hf=water(p,t);
 let eps=vec2f(1.4,0.);
 let grad=vec2f(water(p+eps,t)-water(p-eps,t),water(p+eps.yx,t)-water(p-eps.yx,t));
 let n=normalize(vec3f(grad*3.75,1.));
 let ray=reflect(vec3f(0.,0.,-1.),n);
 let lit=dot(ray,normalize(vec3f(direction(t-.8),.78)));
 let offset=vec2f(22.,47.)+16.*direction(t);
 let dist=length(p-offset);
 let wavefront=fract(dist/110.-2.*t/TAU);
 let crest=gauss((wavefront-.5)*16.);
 let bands=wave((p.y+hf*5.7)*.039-.027*p.x+2.*t+1.4*n.x);
 let caustic=lobe(wave(n.y*4.+n.x*1.81+hf*.48),12.);
 let area=1.-smoothstep(143.,368.,r);
 let core=1.-smoothstep(170.,192.,r);
 let light=.084+.246*bands+.23*caustic+.27*crest+.065*hf;
 var c=mix(vec3f(.032,.013,.102),vec3f(.976,.964,1.),L)+ink*(.33+1.36*core)*light*area;
 c+=mix(mauve,vec3f(-.11,-.22,.0),L)*(.089*hf+.16*caustic)*area;
 c+=mix(opal,vec3f(-.35,-.07,.02),L)*(.39*lobe(lit,5.)+.50*lobe(lit,43.))*area;
 c+=ink*dotgrid(p+grad*14.,596./53.,1.0+.42*hf)*(.11+.225*area)*(1.-core);
 // Very fine moving diffraction contour outside the cast ring.
 let rr=r+.83*hf;
 let arc=wave(3.*angle-2.*t);
 c+=mix(opal,vec3f(-.39,-.33,.01),L)*(.11+.65*arc)*(gauss((rr-201.)/.86)+.47*gauss((rr-207.)/.67));
 let q=p+(1.-smoothstep(139.,171.,r))*grad*2.85;
 let d=sdf(q);let g=wall(q);
 c+=ink*.34*exp(-abs(d)/10.);
 let shadow=edge(sdf(q-vec2f(.7,5.1)));
 c=mix(c,vec3f(.089,.037,.32),shadow*.83);
 let bevel=1.-smoothstep(0.,7.,-d);
 let normal=normalize(vec3f(g*bevel+.07*n.xy,.89-.71*bevel));
 let s=dot(normal,normalize(vec3f(direction(-t-.9),.8)));
 let ir=wave(.017*p.x-.016*p.y+2.*t+normal.x*1.8+.38*hf);
 let metal=mix(vec3f(.49,.36,1.),mauve,ir);
 var glass=mix(metal,opal,lobe(ir,5.));
 glass*=.74-.28*L;
 glass+=W*(.32*max(.0,s)+.44*lobe(s,18.)+.42*gauss((d+.78)/.79));
 glass+=opal*.36*lobe(wave(normal.y*2.31+angle+t),5.);
 glass+=mauve*.35*crest;
 c=mix(c,glass,edge(d));
 return c;
}

// Distances are in design pixels. A thin line plus a wide, low-energy penumbra.
fn light(x:f32)->f32 {
    return .70*gauss(x/1.04) + .21*gauss(x/6.);
}
fn periodic(x:f32, spacing:f32)->f32 {
    return spacing*(fract(x/spacing+.5)-.5);
}
fn turn(p:vec2f, a:f32)->vec2f {
    let axis=direction(a);
    return vec2f(dot(p,axis),dot(p,vec2f(-axis.y,axis.x)));
}
fn orb(x:f32)->f32 {
    return .82*gauss(x/3.4) + .45*gauss(x/10.) + .14*gauss(x/27.);
}
fn square(p:vec2f)->f32 {
    return max(abs(p.x),abs(p.y));
}

// Scene numbers follow motion::Scene. Each returns three exposures, for the
// brand pigment, the complementary color, and the brightest points of light.
fn setting(p:vec2f, t:f32, scene:u32)->vec3f {
    let r=length(p);
    let a=atan2(p.y,p.x);
    var c=vec3f(0.);
    switch scene {
        case 1u: { // Iris. Sliding blades follow an expanding aperture.
            let h=178.+32.*sin(t);
            let blades=12.*(a+.22*cos(t))+.053*(r-h);
            c.x=smoothstep(h-12.,h+12.,r)*(.32*wave(blades)+.24*lobe(wave(blades),48.));
            c.y=light(r-h)*(.63+.34*cos(blades));
            c.z=orb(length(p-h*direction(t)));
        }
        case 2u: { // Junction. Route a packet across each track switch.
            let row=round(p.y/56.);
            let branch=mix(-1.,1.,step(.5,hash(row+22.)));
            let lane=p.y-row*56.-branch*clamp(abs(p.x)-148.,0.,25.);
            let train=periodic(p.x-branch*t*440./TAU+row*47.,440.);
            c.x=light(lane)*(.28+.55*gauss(train/72.));
            c.y=light(abs(lane)-6.)*.17;
            c.z=orb(length(vec2f(lane,train)));
        }
        case 3u: { // Water. Swell and broken caustics are shaded separately.
            let h=water(p,t);
            let caustic=h-water(p+vec2f(4.,-6.),t);
            c.x=.18+.13*h+.24*caustic;
            c.y=.53*gauss((caustic-.66)*5.);
            c.z=.40*lobe(wave(h*3.+p.x*.015+t),16.)*wave(4.*caustic);
        }
        case 4u: { // Fractal. Reflected triangular branches split four times.
            var q=abs(turn(p,.17*sin(t)));
            for(var i=0;i<4;i++){
                let k=f32(i);
                q=abs(turn(q-vec2f(128.,86.)*exp2(-k),.52+.27*sin(t+k)));
                c.x+=.21*light(q.y);
                c.y+=.41*orb(length(q));
            }
            c.z=.5*gauss(q.y/1.5)*wave(.041*r-2.*t);
        }
        case 5u: { // Veil. Fold light through gauze-like curtains.
            let u=p.x+48.*sin(p.y*.013+t)+25.*cos(p.x*.018-t);
            let fold=wave(.091*u+.012*p.y);
            c.x=fold*(.22+.32*wave(u*.031-t));
            c.y=.33*gauss(periodic(u+12.*sin(t),36.)/1.4);
            c.z=.21*lobe(fold,8.)*wave(.032*p.y+t);
        }
        case 6u: { // Falling. Raindrops with thinning tails.
            let q=turn(p,.24);
            let i=round(q.x/22.);
            let lane=hash(i+39.);
            let y=periodic(q.y+lane*372.-t*370./TAU,370.);
            let x=q.x-i*22.;
            c.x=.51*gauss(x/1.3)*gauss((y+46.)/47.);
            c.y=.83*orb(length(vec2f(x,y)));
            c.z=.47*gauss(x/2.)*gauss(y/5.);
        }
        case 7u: { // Terminal. Short strokes type out on offset baselines.
            let q=p+vec2f(0.,20.*sin(t));
            let row=floor(q.y/20.);
            let word=floor(q.x/45.);
            let key=hash(word+row*53.+433.);
            let x=periodic(q.x+3.,45.);
            let y=periodic(q.y-10.,20.);
            let dx=periodic(q.x+hash(row+56.)*502.-t*615./TAU,615.);
            c.x=(1.-smoothstep(6.,8.,abs(x)-key*11.))*gauss(y/1.4)*(.22+.58*gauss((dx+62.)/66.));
            c.y=.8*gauss(dx/2.8)*gauss(y/6.);
            c.z=.15*gauss(dx/32.);
        }
        case 8u: { // Metronome. A bright beat travels along the pulse line.
            let x=periodic(p.x-322.*t/TAU,322.);
            let y=p.y-55.*sin(x*.16)*gauss(x/17.);
            c.x=light(y)*.9+.25*light(periodic(p.x,15.))*gauss((abs(p.y)-171.)/24.);
            c.y=.47*light(abs(p.y)-177.-10.*sin(t+p.x*.03));
            c.z=orb(length(vec2f(x,y)));
        }
        case 9u: { // Vault. Two lock rings turn against one another.
            let dial=abs(r-216.);
            let ticks=wave(54.*a+select(2.,-3.,r>216.)*t);
            c.x=.45*gauss(dial/21.)*ticks+.29*light(dial-27.);
            c.y=.72*light(dial-14.)*wave(4.*a-t);
            c.z=orb(length(turn(p,t)-vec2f(191.,0.)));
        }
        case 10u: { // Dial. A sweep picks out the raised markings.
            let pos=wave(a+1.57+1.93*cos(t));
            let rail=wave(a+1.57);
            let width=12.+10.*wave(14.*a);
            c.x=rail*gauss((r-222.)/width)*lobe(wave(126.*a),5.)*(.51+.67*pos);
            c.y=light(r-189.)*rail;
            c.z=lobe(pos,250.)*gauss((r-210.)/46.);
        }
        case 11u: { // Bars. Mirrored frequency bins.
            let bin=round(p.x/16.);
            let beat=wave(.62*bin-3.*t)+wave(.37*bin+2.*t);
            let h=40.+96.*beat;
            let stripe=gauss(periodic(p.x,16.)/3.2);
            c.x=.49*stripe*(1.-smoothstep(h-8.,h,abs(p.y)));
            c.y=.92*stripe*gauss((abs(p.y)-h-6.)/3.);
            c.z=.32*gauss((abs(p.y)-h)/13.);
        }
        case 12u: { // Gate. A pair of closing rectangular frames.
            let q=vec2f(abs(p.x)-53.-32.*sin(t),p.y*.81);
            let d=max(q.x,abs(q.y))-160.;
            c.x=.26*light(periodic(d,16.))*gauss(d/45.);
            c.y=.62*light(d);
            c.z=.8*orb(length(vec2f(d,p.y-148.*sin(t))));
        }
        case 13u: { // Eclipse. Occulted disc and diffracted corona.
            let u=length(p-26.*direction(t));
            let disc=smoothstep(185.,191.,u);
            c.x=.63*disc*gauss((r-174.)/52.);
            c.y=disc*gauss((r-185.)/13.)+.28*light(u-187.);
            c.z=.86*orb(length(p+195.*direction(t)));
        }
        case 14u: { // Portal. Nested ellipses accelerate towards the viewer.
            let q=turn(p,.44*sin(t));
            let z=log2(max(length(q*vec2f(.82,1.)),1.));
            let d=periodic(128.*z-52.*t/TAU,52.);
            c.x=.34*light(d)+.094*gauss((d+5.)/9.);
            c.y=.6*light(d-6.)*wave(a*3.+t);
            c.z=.63*gauss(d/4.)*lobe(wave(4.*a-2.*t),12.);
        }
        case 15u: { // Lattice. Crossed wires and a moving band of intersections.
            let q=turn(p,.7854)+vec2f(12.*sin(t),12.*cos(t));
            let d=vec2f(periodic(q.x,30.),periodic(q.y,30.));
            let wavefront=lobe(wave(r*.048-2.*t),4.);
            c.x=.17*(light(d.x)+light(d.y));
            c.y=orb(length(d))*(.18+.7*wavefront);
            c.z=.58*gauss(length(d)/2.45)*wavefront;
        }
        case 16u: { // Constellation. Stars drift on connected orbits.
            let unit=TAU/17.;
            let i=round((a-.14*sin(t))/unit);
            let q=turn(p,i*unit+.14*sin(t));
            let home=vec2f(211.+44.*sin(i*unit*6.+t),0.);
            for(var k=-1;k<=1;k+=2){
                let b=unit*f32(k);
                let link=(211.+44.*sin((i*unit+b)*6.+t))*direction(b)-home;
                let d=q-home;
                c.x+=.36*light(length(d-link*clamp(dot(d,link)/dot(link,link),0.,1.)));
            }
            c.y=orb(length(q-home));
            c.z=.94*gauss(length(q-home)/3.5);
        }
        case 17u: { // Strata. Stacked terraces of shifting depth.
            let q=turn(p,-.36);
            let h=q.y+.29*abs(q.x)+14.*sin(.018*q.x+t);
            let tier=round(h/26.);
            let d=periodic(h,26.);
            c.x=gauss((d+4.)/7.)*(.08+.25*wave(tier*.85+t));
            c.y=light(d)*(.12+.37*wave(tier*.85+2.*t));
            c.z=gauss(d/2.)*gauss((q.x-110.*cos(t+tier*.16))/33.);
        }
        case 18u: { // Cloud. Layered ribbons of illuminated vapor.
            var q=p*.012;
            for(var i=1;i<=4;i++){
                let j=f32(i);
                q+=.84*sin(q.yx+vec2f(t,-t)+j);
                c.x+=.086*wave(q.x+q.y+j);
                c.y+=.09*gauss(sin(q.y+q.x)/.42);
                q=turn(q,.78)*1.22;
            }
            c.z=.24*gauss(sin(q.y+q.x)/.22);
        }
        case 19u: { // Fireballs. Two successive bursts of tapered sparks.
            for(var i=0;i<2;i++){
                let k=f32(i);
                let phase=fract(t/TAU+k*.5);
                let rays=48.+29.*k;
                let u=a*rays/TAU+k*.3;
                let id=round(fract(round(u)/rays)*rays);
                let tip=(.57+.56*hash(id+4.))*335.*sqrt(phase);
                let across=periodic(u,1.)*r*TAU/rays;
                let strength=sin(phase*3.14159);
                c.x+=strength*gauss(across/1.6)*gauss((r-tip+35.)/39.);
                c.y+=strength*orb(length(vec2f(r-tip,across)));
                c.z+=strength*gauss((r-tip)/5.)*gauss(across/2.);
            }
        }
        case 20u: { // Twins. Two bodies circumnavigate tilted planes.
            for(var i=0;i<2;i++){
                let k=f32(i);
                let q=turn(p,.86-1.72*k);
                let axis=vec2f(263.,136.+21.*sin(t));
                let d=(length(q/axis)-1.)*171.;
                let phase=t*(1.-2.*k)+3.14*k;
                c.x+=.51*light(d);
                c.y+=.5*gauss(d/6.)*lobe(wave(atan2(q.y/axis.y,q.x/axis.x)-phase),5.);
                c.z+=orb(length(q-axis*direction(phase)));
            }
        }
        case 21u: { // Plaits. Six cables braided across the card.
            let q=turn(p,.59);
            for(var i=0;i<6;i++){
                let k=f32(i);
                let phase=.021*q.x+t+k*TAU/6.;
                let d=abs(q.y)-178.-60.*sin(phase);
                c.x+=.45*light(d)*(.25+.75*wave(phase+1.57));
                c.y+=.22*gauss(d/6.);
                c.z+=gauss(d/2.)*gauss((q.x-192.*cos(t+.7*k))/17.);
            }
        }
        case 22u: { // Shell. Curling bands of nacre.
            let u=13.*a+.079*r+1.6*sin(.016*r-t)+t;
            let ridge=wave(u);
            c.x=.38*ridge*wave(.033*r-t);
            c.y=.29*lobe(ridge,8.)+.14*wave(3.*a+t);
            c.z=.44*lobe(wave(u+.51),102.)*wave(3.*a-t);
        }
        case 23u: { // Horizon. A sun over reflected wavelets.
            let h=143.+23.*sin(t);
            let dy=p.y-h;
            let ripple=wave(1.19*p.y+sin(.13*p.x+t)+2.*t);
            let disk=length(p-vec2f(0.,h));
            c.x=.5*gauss(dy/43.)+.18*gauss(disk/180.);
            c.y=select(.38*light(disk-193.),.72*ripple*gauss((p.x+36.*sin(t))/98.),dy>0.);
            c.z=light(dy)*.68;
        }
        case 24u: { // Hive. Hexagonal cells fill from their centers.
            let spacing=vec2f(54.,93.53);
            let b=(fract(p/spacing+.5)-.5)*spacing;
            let d=(fract(p/spacing)-.5)*spacing;
            let q=select(b,d,dot(d,d)<dot(b,b));
            let radius=max(abs(q.x),dot(abs(q),vec2f(.5,.866)));
            let beat=wave(length(p-q)*.029-2.*t);
            c.x=light(radius-26.)*(.17+.39*beat);
            c.y=.23*light(radius-22.*beat)*beat;
            c.z=orb(length(q))*lobe(beat,5.)*.77;
        }
        case 25u: { // Flower. Petals of staggered length unfurl.
            for(var i=0;i<3;i++){
                let k=f32(i);
                let u=(8.+2.*k)*a+(.29+k*.4)*sin(t);
                let d=r-166.-28.*sin(t+k)-65.*wave(u);
                c.x+=.37*light(d);
                c.y+=.2*gauss((d+9.)/18.);
                c.z+=.38*lobe(wave(u),16.)*gauss(d/5.);
            }
        }
        case 26u: { // Ticket. A strip of embossed bars crosses a scanning head.
            let q=turn(p,-.13);
            let x=q.x+37.*sin(t);
            let band=abs(q.y)-198.;
            let bar=hash(round(x/7.)+65.);
            let beam=gauss((x-265.*cos(t))/18.);
            c.x=gauss(periodic(x,7.)/(.75+1.6*bar))*gauss(band/(11.+26.*bar))*.64;
            c.y=.38*light(abs(band)-40.);
            c.z=.92*beam*gauss(band/46.);
        }
        case 28u: { // Focus. Framing brackets and optical bokeh.
            let q=abs(p)-(198.+19.*cos(t));
            let d=max(q.x,q.y);
            c.x=light(d)*smoothstep(-59.,-45.,min(q.x,q.y));
            for(var i=0;i<8;i++){
                let k=f32(i);
                let lens=p-vec2f(217.,221.+47.*sin(t+2.*k))*direction(k*TAU/8.+.27*sin(t));
                let size=11.+34.*wave(t+2.*k);
                c.y+=.27*gauss(length(lens)/size);
                c.z+=.38*gauss((length(lens)-size)/2.);
            }
        }
        case 29u: { // Peaks. Moving contour lines over folded ridges.
            let h=abs(p.y)-154.-38.*sin(p.x*.024+t)-17.*sin(p.x*.057-t);
            let wavelet=wave(.044*p.x+.079*h+t);
            c.x=.51*gauss(h/71.)*wavelet;
            c.y=light(periodic(h,15.))*.37*gauss(h/79.);
            c.z=light(h)*wavelet;
        }
        case 30u: { // Helix. Alternating highlights on the near strand.
            let q=turn(p,-.29);
            let phase=.021*q.y+t;
            let x=abs(q.x);
            let width=189.*sin(phase);
            c.x=.52*light(x-abs(width))+.13*gauss((x-abs(width))/16.);
            c.y=.24*light(periodic(q.y,12.))*(1.-smoothstep(abs(width),abs(width)+5.,x));
            c.z=gauss((q.x-width)/4.)*gauss(periodic(q.y,12.)/2.9);
        }
        case 31u: { // Pages. Thin sheets fan open about a single lower corner.
            for(var i=0;i<7;i++){
                let k=f32(i)-3.;
                let q=turn(p-vec2f(-143.,171.),k*(.062+.057*wave(t)))+vec2f(-143.,171.);
                let d=max(abs(q.x)-161.,abs(q.y)-194.);
                c.x+=.33*light(d);
                c.y+=.12*gauss(d/6.);
                c.z+=.74*gauss(d/2.)*gauss((q.y-159.*sin(t+k*.28))/23.);
            }
        }
        default: {}
    }
    return c;
}

// The second motion follows the silhouette itself. These treatments also
// direct the light that falls on the surroundings and the edge of the mark.
fn material(p:vec2f,t:f32,finish:u32,d:f32,n:vec3f)->vec3f {
    let r=length(p);
    let a=atan2(p.y,p.x);
    let x=p.x+.32*p.y;
    var sheen=vec3f(0.);
    switch finish {
        case 0u: { // Scan
            let u=x-928.*(fract(t/TAU+.37)-.5);
            sheen=vec3f(gauss(u/49.),gauss((u-18.)/9.),gauss(u/2.9));
        }
        case 1u: { // Dispersion in a rotating prism
            let facet=dot(p,direction(t))*.046+2.8*n.y+1.6*n.x;
            sheen=pow(.5+.5*cos(facet+vec3f(-.65,0.,.65)),vec3f(4.));
        }
        case 2u: { // Split the beam in two
            let u=abs(p.x+.29*p.y)-173.*wave(t);
            sheen=vec3f(gauss(u/42.),gauss((u+31.)/9.),gauss(u/4.));
        }
        case 3u: { // Hammered gold
            let sun=wave(.024*x-2.*t+2.3*n.x+.7*n.y);
            sheen=vec3f(.32*sun,sun,lobe(sun,15.));
        }
        case 4u: { // Drifting clouds
            let fog=wave(.031*p.x+.7*sin(.04*p.y+t)+2.*sin(t));
            sheen=vec3f(.32*fog,.58*fog,lobe(fog,9.)*.67);
        }
        case 5u: { // Concentric pulses
            let u=periodic(r-115.*t/TAU,115.);
            sheen=vec3f(gauss(u/32.),gauss((u-12.)/12.),gauss(u/4.));
        }
        case 6u: { // Interference between silk fibers
            let u=p.y+.22*p.x+15.*sin(.017*p.x-t);
            let v=wave(.071*u+2.*t);
            sheen=vec3f(v,v*.5,lobe(v,5.)*wave(u*1.58));
        }
        case 7u: { // Travelling pixel clusters
            let q=floor(p/13.);
            let v=wave(.62*q.x-.37*q.y+2.*t+hash(q.x+71.*q.y)*2.);
            sheen=vec3f(.73*v,lobe(v,5.),lobe(v,14.)*dotgrid(p-6.5,13.,4.5));
        }
        case 8u: { // Dual arc
            let v=wave(2.*a-2.*t+.02*r);
            sheen=vec3f(v,lobe(v,3.),lobe(v,18.));
        }
        case 9u: { // Standing wave
            let b=p.y-125.*sin(.014*p.x+t)*cos(t);
            sheen=vec3f(gauss(b/58.),gauss(b/23.),gauss(b/4.));
        }
        case 10u: { // Sparks climbing the mark
            let flame=wave(.043*p.y+.89*sin(p.x*.047+t)+2.*t);
            let v=flame*wave(.093*x-t);
            sheen=vec3f(flame*.35,flame*.75,lobe(v,3.));
        }
        default: { // Pearl
            let v=wave(.019*x+.013*p.y+2.*n.x+1.6*n.y+t);
            sheen=vec3f(v,1.-v,lobe(v,4.)*.63+.22);
        }
    }
    return sheen*(.84+.16*wave(d*.53+t));
}

fn enamel(p:vec2f,t:f32,L:f32)->vec3f {
    let scene=u32(uniforms.input.y);
    let finish=u32(uniforms.accent.w);
    let tint=uniforms.accent.rgb;
    let dye=tint/max(.65,max(tint.x,max(tint.y,tint.z)));
    let warm=finish==3u || finish==10u;
    let glint=select(mix(dye.gbr,W,.41),vec3f(1.,.68,.19),warm);
    let ink=mix(dye,-(.86*W-.58*dye),L);
    let counter=mix(glint,-(.91*W-.75*glint),L);
    let d=sdf(p);
    let r=length(p);
    let bevel=1.-smoothstep(.1,12.,-d);
    let n=normalize(vec3f(wall(p)*bevel,1.-.82*bevel));
    let roll=.27*sin(t+f32(finish));
    let v=normalize(vec3f(direction(t-.94),.69));
    let spec=max(0.,dot(n,v));
    let sheen=material(p,t,finish,d,n);
    let field=setting(p,t,scene);
    let fall=1.-smoothstep(224.,384.,r);
    let brightness=.62+.23*wave(t+1.7*f32(finish));
    var bg=mix(vec3f(.012,.018,.041),vec3f(.978,.982,.998),L);
    bg+=ink*(.12*gauss(r/238.)+(.046+.09*fall)*dotgrid(p,11.25,.79));
    let highlights=mix(.85*W,ink,L);
    let exposure=field.x*ink+field.y*counter+field.z*highlights;
    bg+=exposure*brightness*fall*(.63+.37*smoothstep(6.,56.,d))*(1.-.31*L);
    bg+=ink*exp(-abs(d)/14.)*(.205+.24*sheen.z);
    let shadow=sdf(p-vec2f(1.5,6.));
    let under=mix(vec3f(.017,.018,.092),tint*.61,wave(.044*(p.x+.5*p.y)+t));
    bg=mix(bg,under,edge(shadow));
    let sweep=wave(.016*p.x-.014*p.y+roll+1.5*n.x+2.3*n.y);
    var face=mix(.36*dye,dye,sweep*.79+.21);
    face+=.19*dye*sheen.x+.39*glint*sheen.y+.16*W;
    face*=1.-.48*L;
    face=mix(face,face*.42,bevel*.87);
    face+=glint*.39*spec+.72*W*lobe(spec,22.);
    face+=W*(.45-.17*L)*sheen.z;
    face+=mix(glint,W,.56)*gauss((d+1.28)/1.15)*(.64-.25*L);
    face+=glint*.19*gauss((d+8.)/1.17);
    return mix(bg,face,edge(d));
}

@fragment fn fs(@builtin(position) f:vec4f)->@location(0) vec4f{
 let p=f.xy*600./uniforms.input.w-300.;
 let t=TAU*fract(uniforms.input.x/5.);
 var c=vec3f(0.);
 switch u32(uniforms.input.y){
    case 0u:{ c=silicon(p,t,uniforms.input.z); }
    case 27u:{ c=orchard(p,t,uniforms.input.z); }
    case 32u:{ c=tide(p,t,uniforms.input.z); }
    default:{ c=enamel(p,t,uniforms.input.z); }
 }
 let shoulder=min(c,W*.78)+.22*(W-exp(-4.545*max(c-W*.78,vec3f(0.))));
 return vec4f(clamp(mix(shoulder,c,.65*uniforms.input.z),vec3f(0.),W),1.);
}

//! In-memory editor viewport and exact ray-to-Minecraft-UV picking.
use super::*;
#[derive(Clone,Copy,Debug)]
pub struct View {pub yaw:i32,pub pitch:i32,pub zoom:i32,pub parts:[bool;6],pub base:bool,pub outer:bool,pub target:u8,pub grid:bool}
impl Default for View {fn default()->Self{Self{yaw:-18,pitch:7,zoom:105,parts:[true;6],base:true,outer:true,target:1,grid:false}}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Surface {pub x:u32,pub y:u32,pub part:u8,pub layer:u8,pub face:u8,pub rect:(u32,u32,u32,u32)}
struct Piece {part:u8,layer:u8,item:SceneBox}
fn scene(skin:&RgbaImage,slim:bool,v:View)->Vec<Piece>{
    let tex=Arc::new(skin.clone());let arm=if slim{3.0}else{4.0};let mut out=vec![];
    for (part,name,lo,hi) in [
        (0,"head",[-4.,24.,-4.],[4.,32.,4.]),(1,"body",[-4.,12.,-2.],[4.,24.,2.]),
        (2,"right_arm",[-4.-arm,12.,-2.],[-4.,24.,2.]),(3,"left_arm",[4.,12.,-2.],[4.+arm,24.,2.]),
        (4,"right_leg",[-4.,0.,-2.],[0.,12.,2.]),(5,"left_leg",[0.,0.,-2.],[4.,12.,2.])]{
        if !v.parts[part as usize]{continue}
        for layer in 1..=2 {if (layer==1&&!v.base)||(layer==2&&!v.outer){continue}let expand=if layer==1{0.0}else if part==0{0.5}else{0.25};
            out.push(Piece{part,layer,item:SceneBox{min:Vec3::new(lo[0]-expand,lo[1]-expand,lo[2]-expand),max:Vec3::new(hi[0]+expand,hi[1]+expand,hi[2]+expand),texture:tex.clone(),uvs:skin_uv(name,layer==2,slim),transform:Transform::default(),alpha_test:layer==2,brightness:1.0}});
        }
    }out
}
fn camera(v:View)->(Vec3,Vec3,Vec3,Vec3,f64){
    let y=(v.yaw as f64).to_radians();let p=(v.pitch.clamp(-85,85)as f64).to_radians();let dir=Vec3::new(y.sin()*p.cos(),-p.sin(),y.cos()*p.cos()).normalized();let right=Vec3::new(0.,1.,0.).cross(dir).normalized();let up=dir.cross(right).normalized();
    let mut bounds=[f64::MAX,f64::MAX,f64::MIN,f64::MIN];for(i,[x0,y0,x1,y1])in[[-4.,24.,4.,32.],[-4.,12.,4.,24.],[-8.,12.,-4.,24.],[4.,12.,8.,24.],[-4.,0.,0.,12.],[0.,0.,4.,12.]].into_iter().enumerate(){if v.parts[i]{bounds[0]=bounds[0].min(x0);bounds[1]=bounds[1].min(y0);bounds[2]=bounds[2].max(x1);bounds[3]=bounds[3].max(y1);}}
    if !v.parts.iter().any(|p|*p){bounds=[-8.,0.,8.,32.];}let center=Vec3::new((bounds[0]+bounds[2])*0.5,(bounds[1]+bounds[3])*0.5,0.);let span=(bounds[3]-bounds[1]+6.).max((bounds[2]-bounds[0]+4.)/0.75)*100./v.zoom.clamp(65,180)as f64;
    (center-dir*72.,dir,right,up,span)
}
fn ray(v:View,x:f64,y:f64)->(Vec3,Vec3){let(c,d,r,u,h)=camera(v);(c+r*((x-0.5)*h*0.75)+u*((0.5-y)*h),d)}
#[inline]fn slab_inverse(origin:f64,inverse:f64,min:f64,max:f64)->Option<(f64,f64)>{if inverse.is_infinite(){return if origin<min||origin>max{None}else{Some((f64::NEG_INFINITY,f64::INFINITY))}}let a=(min-origin)*inverse;let b=(max-origin)*inverse;Some((a.min(b),a.max(b)))}
#[inline]fn intersect(origin:Vec3,dir:Vec3,inv:Vec3,item:&SceneBox)->Option<Hit>{
    let(a,b)=slab_inverse(origin.x,inv.x,item.min.x,item.max.x)?;let(c,d)=slab_inverse(origin.y,inv.y,item.min.y,item.max.y)?;let(e,f)=slab_inverse(origin.z,inv.z,item.min.z,item.max.z)?;let enter=a.max(c).max(e);let exit=b.min(d).min(f);if exit<enter{return None}let t=if enter>1e-6{enter}else if exit>1e-6{exit}else{return None};let p=origin+dir*t;let eps=1e-4;
    let(face,n)=if(p.z-item.min.z).abs()<eps{(Face::Front,Vec3::new(0.,0.,-1.))}else if(p.z-item.max.z).abs()<eps{(Face::Back,Vec3::new(0.,0.,1.))}else if(p.x-item.min.x).abs()<eps{(Face::Left,Vec3::new(-1.,0.,0.))}else if(p.x-item.max.x).abs()<eps{(Face::Right,Vec3::new(1.,0.,0.))}else if(p.y-item.max.y).abs()<eps{(Face::Top,Vec3::new(0.,1.,0.))}else{(Face::Bottom,Vec3::new(0.,-1.,0.))};Some(Hit{t,face,local:p,normal_world:n})
}
fn surface(p:&Piece,h:Hit)->Surface{let(u,v)=face_coordinates(h.face,h.local,p.item.min,p.item.max);let uv=p.item.uvs.for_face(h.face);Surface{x:(uv.x1+(uv.x2-uv.x1)*u.clamp(0.,0.999999)).floor().clamp(0.,63.)as u32,y:(uv.y1+(uv.y2-uv.y1)*v.clamp(0.,0.999999)).floor().clamp(0.,63.)as u32,part:p.part,layer:p.layer,face:h.face as u8,rect:(uv.x1 as u32,uv.y1 as u32,(uv.x2-uv.x1)as u32,(uv.y2-uv.y1)as u32)}}
pub fn pick(skin:&RgbaImage,slim:bool,view:View,x:f64,y:f64)->Option<Surface>{
    if !(0.0..1.0).contains(&x)||!(0.0..1.0).contains(&y){return None}let(origin,dir)=ray(view,x,y);let inv=Vec3::new(1./dir.x,1./dir.y,1./dir.z);let mut found=None;let mut near=f64::MAX;
    for piece in scene(skin,slim,view){if piece.layer!=view.target{continue}if let Some(h)=intersect(origin,dir,inv,&piece.item){if h.t<near{near=h.t;found=Some(surface(&piece,h));}}}found
}
pub fn render(skin:&RgbaImage,slim:bool,view:View,interactive:bool,hover:Option<Surface>)->RgbaImage{
    let (w,h)=if interactive{(210,280)}else{(360,480)};let scene=scene(skin,slim,view);let(c,d,r,u,span)=camera(view);let inv=Vec3::new(1./d.x,1./d.y,1./d.z);let light=Vec3::new(-0.5,0.9,-0.8).normalized();let mut img=RgbaImage::new(w,h);
    for py in 0..h{let sy=(0.5-(py as f64+0.5)/h as f64)*span;
        for px in 0..w{let sx=((px as f64+0.5)/w as f64-0.5)*span*0.75;let origin=c+r*sx+u*sy;let mut first:Option<(f64,Rgba<u8>)>=None;let mut second:Option<(f64,Rgba<u8>)>=None;
            for p in &scene{let Some(hit)=intersect(origin,d,inv,&p.item)else{continue};let uv=surface(p,hit);let mut color=*skin.get_pixel(uv.x,uv.y);if color[3]==0{continue}
                let shade=0.77+hit.normal_world.dot(light).max(0.)*0.23;for k in 0..3{color[k]=(color[k]as f64*shade)as u8;}
                if view.grid{let(a,b)=face_coordinates(hit.face,hit.local,p.item.min,p.item.max);let rect=p.item.uvs.for_face(hit.face);let fu=(a*(rect.x2-rect.x1)).fract();let fv=(b*(rect.y2-rect.y1)).fract();if fu<0.045||fv<0.045{for k in 0..3{color[k]=(color[k]as f64*0.6)as u8;}}}
                if hover.is_some_and(|t|t.x==uv.x&&t.y==uv.y&&t.layer==p.layer&&t.part==p.part){for k in 0..3{color[k]=((color[k]as u16+ [255,210,112][k])/2)as u8;}}
                match first{None=>first=Some((hit.t,color)),Some((t,_))if hit.t<t=>{second=first;first=Some((hit.t,color));},_=>if second.is_none_or(|(t,_)|hit.t<t){second=Some((hit.t,color));}}
            }
            if let Some((_,mut color))=first{if color[3]<255{if let Some((_,behind))=second{let a=color[3]as u16;for k in 0..3{color[k]=((color[k]as u16*a+behind[k]as u16*(255-a))/255)as u8;}color[3]=255;}}img.put_pixel(px,py,color);}
        }
    }img
}
#[cfg(test)]mod tests{use super::*;
    #[test]fn front_back_and_hidden_parts_pick_the_correct_uv(){let skin=RgbaImage::from_pixel(64,64,Rgba([100,120,140,255]));let mut v=View{yaw:0,pitch:0,zoom:100,..Default::default()};let h=pick(&skin,false,v,0.5,0.18).unwrap();assert_eq!(h.part,0);assert!((8..16).contains(&h.x)&&(8..16).contains(&h.y));v.yaw=180;let h=pick(&skin,false,v,0.5,0.18).unwrap();assert!((24..32).contains(&h.x));v.parts[0]=false;assert!(pick(&skin,false,v,0.5,0.18).is_none_or(|h|h.part!=0));}
    #[test]fn transparent_outer_layer_is_paintable_without_painting_base(){let skin=RgbaImage::new(64,64);let v=View{yaw:0,pitch:0,target:2,..Default::default()};let h=pick(&skin,true,v,0.5,0.18).unwrap();assert_eq!(h.layer,2);assert!((40..48).contains(&h.x));assert!(pick(&skin,true,View{outer:false,..v},0.5,0.18).is_none());}
    #[test]fn all_views_produce_valid_face_coordinates(){let skin=RgbaImage::new(64,64);for yaw in [-180,-90,0,90,180]{for pitch in [-80,-30,0,30,80]{for target in [1,2]{let v=View{yaw,pitch,target,..Default::default()};for y in 1..20{for x in 1..20{if let Some(h)=pick(&skin,false,v,x as f64/20.,y as f64/20.){let(a,b,w,d)=h.rect;assert!(h.x>=a&&h.x<a+w&&h.y>=b&&h.y<b+d);}}}}}}}
}

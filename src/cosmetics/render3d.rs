//! Lightweight software renderer for the ImProfile player preview.
//!
//! Slint stays a small native GUI, so the launcher renders the Minecraft
//! character into a transparent PNG without adding a browser/WebGL runtime.

pub mod editor;

use std::{
    fs,
    path::PathBuf,
    sync::Arc,
};

use image::{Rgba, RgbaImage};

use crate::core::{models::OfflineProfile, paths::AppPaths};

use super::{find_object, sha256_hex};

const PREVIEW_WIDTH: u32 = 420;
const PREVIEW_HEIGHT: u32 = 500;

#[derive(Debug, Clone, Copy)]
pub struct PreviewOptions {
    pub yaw: i32,
    pub pitch: i32,
    pub zoom_percent: i32,
}

impl Default for PreviewOptions {
    fn default() -> Self { Self { yaw: -18, pitch: 7, zoom_percent: 108 } }
}

#[derive(Clone, Copy, Debug, Default)]
struct Vec3 { x: f64, y: f64, z: f64 }

impl Vec3 {
    const fn new(x: f64, y: f64, z: f64) -> Self { Self { x, y, z } }
    fn dot(self, other: Self) -> f64 { self.x * other.x + self.y * other.y + self.z * other.z }
    fn cross(self, other: Self) -> Self {
        Self::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }
    fn length(self) -> f64 { self.dot(self).sqrt() }
    fn normalized(self) -> Self { let len = self.length().max(1e-9); self * (1.0 / len) }
}

impl std::ops::Add for Vec3 { type Output = Vec3; fn add(self, o: Vec3) -> Vec3 { Vec3::new(self.x+o.x,self.y+o.y,self.z+o.z) } }
impl std::ops::Sub for Vec3 { type Output = Vec3; fn sub(self, o: Vec3) -> Vec3 { Vec3::new(self.x-o.x,self.y-o.y,self.z-o.z) } }
impl std::ops::Mul<f64> for Vec3 { type Output = Vec3; fn mul(self, s: f64) -> Vec3 { Vec3::new(self.x*s,self.y*s,self.z*s) } }

#[derive(Clone, Copy, Debug)]
struct Mat3 { c0: Vec3, c1: Vec3, c2: Vec3 }
impl Mat3 {
    const fn identity() -> Self { Self { c0:Vec3::new(1.0,0.0,0.0), c1:Vec3::new(0.0,1.0,0.0), c2:Vec3::new(0.0,0.0,1.0) } }
    fn apply(self, v:Vec3)->Vec3 { self.c0*v.x + self.c1*v.y + self.c2*v.z }
}

#[derive(Clone, Copy, Debug)]
struct Transform {
    translation: Vec3,
    rotation: Mat3,
    inverse_rotation: Mat3,
    scale: f64,
}

impl Default for Transform {
    fn default() -> Self { Self { translation:Vec3::default(), rotation:Mat3::identity(), inverse_rotation:Mat3::identity(), scale:1.0 } }
}

#[derive(Clone, Copy, Debug)]
struct UvRect { x1: f64, y1: f64, x2: f64, y2: f64 }
impl UvRect {
    const fn new(x: f64, y: f64, w: f64, h: f64) -> Self { Self { x1:x, y1:y, x2:x+w, y2:y+h } }
    fn sample(self, u: f64, v: f64, image: &RgbaImage) -> Rgba<u8> {
        let u = u.clamp(0.0, 0.999_999);
        let v = v.clamp(0.0, 0.999_999);
        let px = self.x1 + (self.x2 - self.x1) * u;
        let py = self.y1 + (self.y2 - self.y1) * v;
        let x = px.floor().clamp(0.0, image.width().saturating_sub(1) as f64) as u32;
        let y = py.floor().clamp(0.0, image.height().saturating_sub(1) as f64) as u32;
        *image.get_pixel(x, y)
    }
}

#[derive(Clone, Copy, Debug)]
struct FaceUvs { front:UvRect, back:UvRect, left:UvRect, right:UvRect, top:UvRect, bottom:UvRect }
impl FaceUvs {
    fn for_face(self, face: Face) -> UvRect { match face { Face::Front=>self.front,Face::Back=>self.back,Face::Left=>self.left,Face::Right=>self.right,Face::Top=>self.top,Face::Bottom=>self.bottom } }
}

#[derive(Clone, Copy, Debug)]
enum Face { Front, Back, Left, Right, Top, Bottom }

#[derive(Clone)]
struct SceneBox {
    min: Vec3,
    max: Vec3,
    texture: Arc<RgbaImage>,
    uvs: FaceUvs,
    transform: Transform,
    alpha_test: bool,
    brightness: f64,
}

#[derive(Clone, Copy)]
struct Hit { t:f64, face:Face, local:Vec3, normal_world:Vec3 }

pub fn render_profile_preview(
    paths: &AppPaths,
    profile: &OfflineProfile,
    options: PreviewOptions,
) -> Result<PathBuf, String> {
    let yaw = normalize_degrees(options.yaw);
    let pitch = options.pitch.clamp(-55,55);
    let zoom = options.zoom_percent.clamp(65,180);
    let mut scene = Vec::<SceneBox>::new();
    build_player_scene(paths, profile, &mut scene)?;

    let mut output = RgbaImage::from_pixel(PREVIEW_WIDTH, PREVIEW_HEIGHT, Rgba([0,0,0,0]));
    let yaw_r = (yaw as f64).to_radians();
    let pitch_r = (pitch as f64).to_radians();
    let view = Vec3::new(yaw_r.sin()*pitch_r.cos(), -pitch_r.sin(), yaw_r.cos()*pitch_r.cos()).normalized();
    let world_up = Vec3::new(0.0,1.0,0.0);
    let right = world_up.cross(view).normalized();
    let up = view.cross(right).normalized();
    let center = Vec3::new(0.0,16.0,0.0);
    let camera = center - view*72.0;
    let view_h = 38.0 * 100.0 / zoom as f64;
    let view_w = view_h * PREVIEW_WIDTH as f64 / PREVIEW_HEIGHT as f64;
    let light = Vec3::new(-0.5, 0.9, -0.8).normalized();

    for py in 0..PREVIEW_HEIGHT {
        let sy = (0.5 - (py as f64 + 0.5)/PREVIEW_HEIGHT as f64) * view_h;
        for px in 0..PREVIEW_WIDTH {
            let sx = ((px as f64 + 0.5)/PREVIEW_WIDTH as f64 - 0.5) * view_w;
            let origin = camera + right*sx + up*sy;
            let mut first: Option<(f64, Rgba<u8>)> = None;
            let mut second: Option<(f64, Rgba<u8>)> = None;
            for item in &scene {
                let Some(hit) = intersect_box(origin, view, item) else { continue; };
                let (u,v)=face_coordinates(hit.face,hit.local,item.min,item.max);
                let mut color=item.uvs.for_face(hit.face).sample(u,v,&item.texture);
                // Fully transparent texels from the Minecraft overlay do not occlude the base model.
                if item.alpha_test && color[3] < 8 { continue; }
                if color[3] == 0 { continue; }
                let diffuse = hit.normal_world.dot(light).max(0.0);
                let shade=(0.70 + diffuse*0.30)*item.brightness;
                for c in 0..3 { color[c]=((color[c] as f64*shade).clamp(0.0,255.0)) as u8; }
                match first {
                    None => first=Some((hit.t,color)),
                    Some((t,_)) if hit.t<t => { second=first; first=Some((hit.t,color)); },
                    _ => match second {
                        None => second=Some((hit.t,color)),
                        Some((t,_)) if hit.t<t => second=Some((hit.t,color)),
                        _ => {}
                    }
                }
            }
            if let Some((_,mut color))=first {
                if color[3] < 255 {
                    if let Some((_,behind))=second {
                        let a=color[3] as u16; let ia=255-a;
                        for c in 0..3 { color[c]=((color[c] as u16*a + behind[c] as u16*ia)/255) as u8; }
                        color[3]=255;
                    }
                }
                output.put_pixel(px,py,color);
            }
        }
    }

    let key = sha256_hex(format!("{}:{}:{}:{}:{}:{}",profile.id,profile.cosmetics.revision,profile.cosmetics.skin_hash,yaw,pitch,zoom).as_bytes());
    let dir=paths.cosmetics.join("previews").join("avatar3d");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target=dir.join(format!("{}-{}.png",&key[..16],profile.cosmetics.model));
    output.save(&target).map_err(|e| e.to_string())?;
    Ok(target)
}

fn build_player_scene(paths:&AppPaths,profile:&OfflineProfile,scene:&mut Vec<SceneBox>)->Result<(),String>{
    let (skin,has_real_skin)=if !profile.cosmetics.skin_hash.is_empty(){
        if let Some(path)=find_object(paths,&profile.cosmetics.skin_hash){
            let img=image::open(path).map_err(|e|e.to_string())?.to_rgba8();
            if img.dimensions()==(64,64){(Arc::new(img),true)}else{(Arc::new(default_skin_texture()),false)}
        }else{(Arc::new(default_skin_texture()),false)}
    }else{(Arc::new(default_skin_texture()),false)};
    let slim=profile.cosmetics.model=="slim";
    let arm_w=if slim{3.0}else{4.0};

    // Base player model: one model unit equals one Minecraft skin pixel.
    push_skin_box(scene,Vec3::new(-4.0,24.0,-4.0),Vec3::new(4.0,32.0,4.0),Arc::clone(&skin),skin_uv("head",false,slim),false,1.0);
    push_skin_box(scene,Vec3::new(-4.0,12.0,-2.0),Vec3::new(4.0,24.0,2.0),Arc::clone(&skin),skin_uv("body",false,slim),false,1.0);
    push_skin_box(scene,Vec3::new(-4.0,0.0,-2.0),Vec3::new(0.0,12.0,2.0),Arc::clone(&skin),skin_uv("right_leg",false,slim),false,0.96);
    push_skin_box(scene,Vec3::new(0.0,0.0,-2.0),Vec3::new(4.0,12.0,2.0),Arc::clone(&skin),skin_uv("left_leg",false,slim),false,0.96);
    push_skin_box(scene,Vec3::new(-4.0-arm_w,12.0,-2.0),Vec3::new(-4.0,24.0,2.0),Arc::clone(&skin),skin_uv("right_arm",false,slim),false,0.97);
    push_skin_box(scene,Vec3::new(4.0,12.0,-2.0),Vec3::new(4.0+arm_w,24.0,2.0),Arc::clone(&skin),skin_uv("left_arm",false,slim),false,0.97);

    if has_real_skin {
        // Minecraft's complete second skin layer: hat, jacket, sleeves and pants.
        push_skin_box(scene,Vec3::new(-4.5,23.5,-4.5),Vec3::new(4.5,32.5,4.5),Arc::clone(&skin),skin_uv("head",true,slim),true,1.02);
        push_skin_box(scene,Vec3::new(-4.25,11.75,-2.25),Vec3::new(4.25,24.25,2.25),Arc::clone(&skin),skin_uv("body",true,slim),true,1.02);
        push_skin_box(scene,Vec3::new(-4.25,-0.25,-2.25),Vec3::new(0.25,12.25,2.25),Arc::clone(&skin),skin_uv("right_leg",true,slim),true,1.01);
        push_skin_box(scene,Vec3::new(-0.25,-0.25,-2.25),Vec3::new(4.25,12.25,2.25),Arc::clone(&skin),skin_uv("left_leg",true,slim),true,1.01);
        push_skin_box(scene,Vec3::new(-4.25-arm_w,11.75,-2.25),Vec3::new(-3.75,24.25,2.25),Arc::clone(&skin),skin_uv("right_arm",true,slim),true,1.01);
        push_skin_box(scene,Vec3::new(3.75,11.75,-2.25),Vec3::new(4.25+arm_w,24.25,2.25),Arc::clone(&skin),skin_uv("left_arm",true,slim),true,1.01);
    }

    Ok(())
}

fn push_skin_box(scene:&mut Vec<SceneBox>,min:Vec3,max:Vec3,texture:Arc<RgbaImage>,uvs:FaceUvs,alpha_test:bool,brightness:f64){
    scene.push(SceneBox{min,max,texture,uvs,transform:Transform::default(),alpha_test,brightness});
}

fn skin_uv(part:&str,overlay:bool,slim:bool)->FaceUvs{
    match (part,overlay) {
        ("head",false)=>atlas_head(8.,8.,24.,8.,0.,8.,16.,8.,8.,0.,16.,0.),
        ("head",true)=>atlas_head(40.,8.,56.,8.,32.,8.,48.,8.,40.,0.,48.,0.),
        ("body",false)=>atlas(20.,20.,32.,20.,16.,20.,28.,20.,20.,16.,28.,16.,8.,12.),
        ("body",true)=>atlas(20.,36.,32.,36.,16.,36.,28.,36.,20.,32.,28.,32.,8.,12.),
        ("right_leg",false)=>atlas(4.,20.,12.,20.,0.,20.,8.,20.,4.,16.,8.,16.,4.,12.),
        ("right_leg",true)=>atlas(4.,36.,12.,36.,0.,36.,8.,36.,4.,32.,8.,32.,4.,12.),
        ("left_leg",false)=>atlas(20.,52.,28.,52.,16.,52.,24.,52.,20.,48.,24.,48.,4.,12.),
        ("left_leg",true)=>atlas(4.,52.,12.,52.,0.,52.,8.,52.,4.,48.,8.,48.,4.,12.),
        ("right_arm",false) if slim=>atlas_arm(44.,20.,51.,20.,40.,20.,47.,20.,44.,16.,47.,16.,3.,12.),
        ("right_arm",true) if slim=>atlas_arm(44.,36.,51.,36.,40.,36.,47.,36.,44.,32.,47.,32.,3.,12.),
        ("left_arm",false) if slim=>atlas_arm(36.,52.,43.,52.,32.,52.,39.,52.,36.,48.,39.,48.,3.,12.),
        ("left_arm",true) if slim=>atlas_arm(52.,52.,59.,52.,48.,52.,55.,52.,52.,48.,55.,48.,3.,12.),
        ("right_arm",false)=>atlas(44.,20.,52.,20.,40.,20.,48.,20.,44.,16.,48.,16.,4.,12.),
        ("right_arm",true)=>atlas(44.,36.,52.,36.,40.,36.,48.,36.,44.,32.,48.,32.,4.,12.),
        ("left_arm",false)=>atlas(36.,52.,44.,52.,32.,52.,40.,52.,36.,48.,40.,48.,4.,12.),
        ("left_arm",true)=>atlas(52.,52.,60.,52.,48.,52.,56.,52.,52.,48.,56.,48.,4.,12.),
        _=>FaceUvs{front:UvRect::new(0.,0.,1.,1.),back:UvRect::new(0.,0.,1.,1.),left:UvRect::new(0.,0.,1.,1.),right:UvRect::new(0.,0.,1.,1.),top:UvRect::new(0.,0.,1.,1.),bottom:UvRect::new(0.,0.,1.,1.)},
    }
}


fn atlas_head(front_x:f64,front_y:f64,back_x:f64,back_y:f64,right_x:f64,right_y:f64,left_x:f64,left_y:f64,top_x:f64,top_y:f64,bottom_x:f64,bottom_y:f64)->FaceUvs{
    FaceUvs{front:UvRect::new(front_x,front_y,8.0,8.0),back:UvRect::new(back_x,back_y,8.0,8.0),right:UvRect::new(right_x,right_y,8.0,8.0),left:UvRect::new(left_x,left_y,8.0,8.0),top:UvRect::new(top_x,top_y,8.0,8.0),bottom:UvRect::new(bottom_x,bottom_y,8.0,8.0)}
}

// Minecraft atlas strips are laid out right/front/left/back around the side row.
fn atlas(front_x:f64,front_y:f64,back_x:f64,back_y:f64,right_x:f64,right_y:f64,left_x:f64,left_y:f64,top_x:f64,top_y:f64,bottom_x:f64,bottom_y:f64,face_w:f64,face_h:f64)->FaceUvs{
    let side_w=if face_w>=8.0{(face_w/2.0).max(1.0)}else{face_w.min(4.0)};
    FaceUvs{
        front:UvRect::new(front_x,front_y,face_w,face_h),
        back:UvRect::new(back_x,back_y,face_w,face_h),
        right:UvRect::new(right_x,right_y,side_w,face_h),
        left:UvRect::new(left_x,left_y,side_w,face_h),
        top:UvRect::new(top_x,top_y,face_w,side_w),
        bottom:UvRect::new(bottom_x,bottom_y,face_w,side_w),
    }
}
fn atlas_arm(front_x:f64,front_y:f64,back_x:f64,back_y:f64,right_x:f64,right_y:f64,left_x:f64,left_y:f64,top_x:f64,top_y:f64,bottom_x:f64,bottom_y:f64,face_w:f64,face_h:f64)->FaceUvs{
    FaceUvs{front:UvRect::new(front_x,front_y,face_w,face_h),back:UvRect::new(back_x,back_y,face_w,face_h),right:UvRect::new(right_x,right_y,4.0,face_h),left:UvRect::new(left_x,left_y,4.0,face_h),top:UvRect::new(top_x,top_y,face_w,4.0),bottom:UvRect::new(bottom_x,bottom_y,face_w,4.0)}
}

fn default_skin_texture()->RgbaImage{
    // One-pixel texture is enough for the fallback because all face UVs clamp.
    RgbaImage::from_pixel(64,64,Rgba([85,115,126,255]))
}

fn intersect_box(origin:Vec3,dir:Vec3,item:&SceneBox)->Option<Hit>{
    let local_origin=item.transform.inverse_rotation.apply(origin-item.transform.translation)*(1.0/item.transform.scale.max(1e-5));
    let local_dir=item.transform.inverse_rotation.apply(dir)*(1.0/item.transform.scale.max(1e-5));
    let (tmin,tmax)=slab(local_origin.x,local_dir.x,item.min.x,item.max.x)?;
    let (tymin,tymax)=slab(local_origin.y,local_dir.y,item.min.y,item.max.y)?;
    let enter=tmin.max(tymin); let exit=tmax.min(tymax); if exit<enter{return None;}
    let (tzmin,tzmax)=slab(local_origin.z,local_dir.z,item.min.z,item.max.z)?;
    let enter=enter.max(tzmin); let exit=exit.min(tzmax); if exit<enter{return None;}
    let t=if enter>1e-6{enter}else if exit>1e-6{exit}else{return None};
    let p=local_origin+local_dir*t;
    let eps=1e-4;
    let (face,n)=if (p.z-item.min.z).abs()<eps{(Face::Front,Vec3::new(0.,0.,-1.))}
        else if (p.z-item.max.z).abs()<eps{(Face::Back,Vec3::new(0.,0.,1.))}
        else if (p.x-item.min.x).abs()<eps{(Face::Left,Vec3::new(-1.,0.,0.))}
        else if (p.x-item.max.x).abs()<eps{(Face::Right,Vec3::new(1.,0.,0.))}
        else if (p.y-item.max.y).abs()<eps{(Face::Top,Vec3::new(0.,1.,0.))}
        else{(Face::Bottom,Vec3::new(0.,-1.,0.))};
    Some(Hit{t,face,local:p,normal_world:item.transform.rotation.apply(n).normalized()})
}
fn slab(origin:f64,dir:f64,min:f64,max:f64)->Option<(f64,f64)>{
    if dir.abs()<1e-9{if origin<min||origin>max{return None;}return Some((f64::NEG_INFINITY,f64::INFINITY));}
    let a=(min-origin)/dir; let b=(max-origin)/dir; Some((a.min(b),a.max(b)))
}

fn face_coordinates(face:Face,p:Vec3,min:Vec3,max:Vec3)->(f64,f64){
    let sx=(max.x-min.x).max(1e-6); let sy=(max.y-min.y).max(1e-6); let sz=(max.z-min.z).max(1e-6);
    match face{
        Face::Front=>((p.x-min.x)/sx,(max.y-p.y)/sy),Face::Back=>((max.x-p.x)/sx,(max.y-p.y)/sy),
        Face::Left=>((p.z-min.z)/sz,(max.y-p.y)/sy),Face::Right=>((max.z-p.z)/sz,(max.y-p.y)/sy),
        Face::Top=>((p.x-min.x)/sx,(p.z-min.z)/sz),Face::Bottom=>((p.x-min.x)/sx,(max.z-p.z)/sz),
    }
}

fn normalize_degrees(value:i32)->i32{let mut v=value%360;if v>180{v-=360;}if v < -180{v+=360;}v}


// SPDX-License-Identifier: GPL-3.0-or-later
//! A real static Linux Wayland client used on the Windows amd64 WHPX guest.
use std::{collections::BTreeMap, io::{Read, Write}, os::{fd::AsRawFd, unix::net::UnixStream}};
fn words(values: &[u32]) -> Vec<u8> { values.iter().flat_map(|n| n.to_le_bytes()).collect() }
fn string(value: &str) -> Vec<u8> { let mut bytes=words(&[value.len() as u32+1]); bytes.extend(value.bytes()); bytes.push(0); while bytes.len()%4!=0 {bytes.push(0)} bytes }
fn word(bytes:&[u8],index:usize)->u32 { u32::from_le_bytes(bytes[index*4..index*4+4].try_into().unwrap()) }
struct Client { socket:UnixStream, next:u32, registry:u32, globals:BTreeMap<String,(u32,u32)>, objects:BTreeMap<u32,&'static str>, surface:u32, xdg:u32, top:u32, shm:u32, icons:u32, stage:u32 }
impl Client {
 fn id(&mut self,kind:&'static str)->u32 {let id=self.next;self.next+=1;self.objects.insert(id,kind);id}
 fn send(&mut self,id:u32,op:u16,body:&[u8]) {let mut bytes=words(&[id,(((body.len()+8) as u32)<<16)|u32::from(op)]);bytes.extend(body);self.socket.write_all(&bytes).unwrap()}
 fn bind(&mut self,interface:&'static str,version:u32,kind:&'static str)->u32 {let (name,available)=self.globals[interface];let id=self.id(kind);let mut body=words(&[name]);body.extend(string(interface));body.extend(words(&[version.min(available),id]));self.send(self.registry,0,&body);id}
 fn buffer(&mut self,width:u32,height:u32,color:u32,checker:bool)->u32 {
  let length=(width*height*4) as usize;
  let fd=unsafe{libc::memfd_create(c"wayland-native-acceptance".as_ptr(),libc::MFD_CLOEXEC)};assert!(fd>=0);
  assert_eq!(unsafe{libc::ftruncate(fd,length as i64)},0);
  let map=unsafe{libc::mmap(std::ptr::null_mut(),length,libc::PROT_READ|libc::PROT_WRITE,libc::MAP_SHARED,fd,0)};assert_ne!(map,libc::MAP_FAILED);
  for y in 0..height {for x in 0..width {unsafe{map.cast::<u32>().add((y*width+x) as usize).write(if checker && ((x/32+y/32)&1)!=0 {0xffc09040} else {color})}}}
  let pool=self.id("pool"); let bytes=words(&[self.shm,(16u32<<16),pool,length as u32]);
  let mut io=libc::iovec{iov_base:bytes.as_ptr() as *mut _,iov_len:bytes.len()};let mut control=[0usize;8];
  let mut message:libc::msghdr=unsafe{std::mem::zeroed()};message.msg_iov=&mut io;message.msg_iovlen=1;message.msg_control=control.as_mut_ptr().cast();message.msg_controllen=unsafe{libc::CMSG_SPACE(4)} as _;
  unsafe{let header=libc::CMSG_FIRSTHDR(&message);(*header).cmsg_level=libc::SOL_SOCKET;(*header).cmsg_type=libc::SCM_RIGHTS;(*header).cmsg_len=libc::CMSG_LEN(4) as _;libc::CMSG_DATA(header).cast::<i32>().write(fd)}
  let sent=unsafe{libc::sendmsg(self.socket.as_raw_fd(),&message,0)};assert!(sent>0);self.socket.write_all(&bytes[sent as usize..]).unwrap();
  let buffer=self.id("buffer");self.send(pool,0,&words(&[buffer,0,width,height,width*4,0]));self.send(pool,1,&[]);
  // The immutable source contents remain retained by the compositor's real FD.
  assert_eq!(unsafe{libc::munmap(map,length)},0);unsafe{libc::close(fd)};buffer
 }
 fn draw(&mut self) {
  let color=match self.stage{0=>0xff203060,1=>0xff306020,_=>0xff602030};let buffer=self.buffer(320,240,color,true);
  let iconbuffer=self.buffer(32,32,if self.stage==0{0xff20d060}else{0xfff08020},false);let icon=self.id("icon");self.send(self.icons,1,&words(&[icon]));self.send(icon,2,&words(&[iconbuffer,1]));self.send(self.icons,2,&words(&[self.top,icon]));
  let title=match self.stage{0=>"Wayland 原生窗口 🚀",1=>"Wayland 点击通过 ✓",_=>"Wayland 键盘通过 A"};self.send(self.top,2,&string(title));
  self.send(self.surface,1,&words(&[buffer,0,0]));self.send(self.surface,9,&words(&[0,0,320,240]));let callback=self.id("frame");self.send(self.surface,3,&words(&[callback]));self.send(self.surface,6,&[]);
  println!("COMMIT stage={} title={title}",self.stage);
 }
 fn event(&mut self)->bool {
  let mut header=[0u8;8];self.socket.read_exact(&mut header).unwrap();let id=word(&header,0);let sizeop=word(&header,1);let op=sizeop&65535;let size=(sizeop>>16) as usize;assert!((8..=65536).contains(&size));let mut body=vec![0;size-8];self.socket.read_exact(&mut body).unwrap();
  match (self.objects.get(&id).copied().unwrap_or(""),op){
   ("display",0)=>panic!("Wayland protocol error: {:?}",body),
   ("registry",0)=>{let name=word(&body,0);let len=word(&body,1) as usize;let interface=std::str::from_utf8(&body[8..8+len-1]).unwrap().to_string();let version=word(&body,2+len.div_ceil(4));self.globals.insert(interface,(name,version));},
   ("sync",0)=>{return false},
   ("wm",0)=>self.send(id,3,&body),
   ("xdg",0)=>{self.send(id,4,&body);
    if self.stage==11 {
     self.stage=12;
     self.send(self.top,12,&[]);
     self.send(self.surface,6,&[]);
    }
    if self.stage==u32::MAX{self.stage=0;self.draw()}},
   ("top",1)=>{println!("PASS CLOSE_FROM_NATIVE");std::process::exit(0)},
   ("frame",0) if self.stage==0 && std::env::var_os("TRAMES_TEST_FULLSCREEN").is_some()=>{
    self.stage=10;
    self.send(self.top,11,&words(&[0]));
    self.send(self.surface,6,&[]);
    println!("REQUEST FULLSCREEN");
   },
   ("frame",0)=>println!("PRESENTED stage={} callback={id}",self.stage),
   ("pointer",3) if word(&body,3)==1=>{self.stage=1;self.draw();println!("PASS POINTER_BUTTON {}",word(&body,2))},
   ("keyboard",3) if word(&body,2)==30 && word(&body,3)==1=>{self.stage=2;self.draw();println!("PASS EVDEV_KEY_A")},
   ("top",0)=>{
    let (w,h)=(word(&body,0),word(&body,1));
    let full=(0..word(&body,2) as usize/4).any(|i|word(&body,3+i)==2);
    println!("CONFIGURE {w}x{h} fullscreen={full}");
    if self.stage==10 && full {
     assert!(w>320 && h>240);
     self.stage=11;
    } else if self.stage==12 && !full {
     assert!(w>0 && h>0 && w<=500 && h<=400);
     println!("PASS FULLSCREEN_RESTORE");
     std::process::exit(0)
    }
   },
   _=>{}
  } true
 }
}
fn main(){
 let directory=std::env::var("XDG_RUNTIME_DIR").unwrap();let display=std::env::var("WAYLAND_DISPLAY").unwrap();let socket=UnixStream::connect(format!("{directory}/{display}")).unwrap();
 let mut c=Client{socket,next:2,registry:0,globals:BTreeMap::new(),objects:BTreeMap::from([(1,"display")]),surface:0,xdg:0,top:0,shm:0,icons:0,stage:u32::MAX};
 c.registry=c.id("registry");c.send(1,1,&words(&[c.registry]));let sync=c.id("sync");c.send(1,0,&words(&[sync]));while c.event(){}
 let compositor=c.bind("wl_compositor",4,"compositor");c.shm=c.bind("wl_shm",1,"shm");let wm=c.bind("xdg_wm_base",1,"wm");c.icons=c.bind("xdg_toplevel_icon_manager_v1",1,"icons");
 let seat=c.bind("wl_seat",1,"seat");let pointer=c.id("pointer");c.send(seat,0,&words(&[pointer]));let keyboard=c.id("keyboard");c.send(seat,1,&words(&[keyboard]));
 c.surface=c.id("surface");c.send(compositor,0,&words(&[c.surface]));c.xdg=c.id("xdg");c.send(wm,2,&words(&[c.xdg,c.surface]));c.top=c.id("top");c.send(c.xdg,1,&words(&[c.top]));c.send(c.top,3,&string("org.trames.NativeAcceptance"));c.send(c.xdg,3,&words(&[0,0,320,240]));
 // A real synchronized child tests rotated, scaled, premultiplied-alpha scene composition.
 if c.globals.contains_key("wl_subcompositor") {
  let sub=c.bind("wl_subcompositor",1,"subcompositor");let surface=c.id("child");c.send(compositor,0,&words(&[surface]));let relation=c.id("subsurface");c.send(sub,1,&words(&[relation,surface,c.surface]));c.send(relation,1,&words(&[40,50]));let pixels=c.buffer(64,128,0x80800000,false);c.send(surface,7,&words(&[1]));c.send(surface,8,&words(&[2]));c.send(surface,1,&words(&[pixels,0,0]));c.send(surface,6,&[]);
 }
 c.send(c.surface,6,&[]);loop{c.event();}
}

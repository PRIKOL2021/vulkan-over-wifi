//! Standalone hardware video path for the 720p OpenArena test.
//! stdin carries framed Annex B access units. stdout carries only ordered ACKs.
mod color;
#[cfg(windows)]
#[path = "../../receiver/src/window.rs"]
mod window;
use std::io;

mod frame {
    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    pub struct Size { pub w:u32, pub h:u32 }
    impl Size {
        pub fn bytes(self)->usize { self.w as usize * self.h as usize * 4 }
        pub fn accepts(self,w:i32,h:i32)->bool {
            let (x,y)=(self.w as i32,self.h as i32);
            (x/2..=4*x).contains(&w) && (y/2..=4*y).contains(&h) && (w*y-h*x).abs()<=x.max(y)
        }
    }
}

fn packet(h: &[u8;20], expected:u32, current:u32) -> io::Result<(u32,usize)> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "invalid video frame");
    let field=|i:usize| u32::from_le_bytes(h[i..i+4].try_into().unwrap());
    let codec=match &h[..4] { b"V264"=>1, b"V265"=>2, _=>return Err(bad()) };
    let len = field(16) as usize;
    if (current!=0 && current!=codec) || field(4)!=expected || field(8)!=1280 || field(12)!=720 ||
        !(5..=8388608).contains(&len) {
        return Err(bad());
    }
    Ok((codec,len))
}

#[cfg(windows)]
mod app {
    use super::*;
    use std::{collections::VecDeque, ffi::c_void,io::{Read,Write},ptr::NonNull,
              sync::mpsc::{sync_channel,RecvTimeoutError},time::{Duration,Instant}};
    extern "C" {
        #[cfg_attr(feature="intel-qsv",link_name="qsv_open")]
        #[cfg_attr(not(feature="intel-qsv"),link_name="nv_open")]
        fn hw_open(id:i32)->*mut c_void;
        #[cfg_attr(feature="intel-qsv",link_name="qsv_close")]
        #[cfg_attr(not(feature="intel-qsv"),link_name="nv_close")]
        fn hw_close(handle:*mut c_void);
        #[cfg_attr(feature="intel-qsv",link_name="qsv_frame")]
        #[cfg_attr(not(feature="intel-qsv"),link_name="nv_frame")]
        fn hw_frame(handle:*mut c_void, data:*const u8, len:u32, pitch:*mut u32)->*const u8;
    }
    struct Decoder(NonNull<c_void>);
    impl Drop for Decoder {
        fn drop(&mut self) { unsafe { hw_close(self.0.as_ptr()); } }
    }
    impl Decoder {
        fn new(id:u32)->io::Result<Self> {
            let ptr=unsafe { hw_open(id as i32) };
            Ok(Self(NonNull::new(ptr).ok_or_else(||io::Error::other("Hardware decoder unavailable"))?))
        }
        fn decode(&mut self, data:&[u8], bgra:&mut[u8])->io::Result<Instant> {
            if !(data.starts_with(&[0,0,1]) || data.starts_with(&[0,0,0,1])) || data.len()>8388608 {
                return Err(io::Error::other("expected Annex B packet"));
            }
            let mut stride=0;
            let source=unsafe { hw_frame(self.0.as_ptr(),data.as_ptr(),data.len() as u32,&mut stride) };
            if source.is_null() || !(1280..=4096).contains(&stride) {
                return Err(io::Error::other("No complete hardware frame"));
            }
            let mapped=Instant::now();
            let pitch=stride as usize;
            // Both backends own a contiguous NV12 buffer valid until the next decode.
            let bytes=unsafe { std::slice::from_raw_parts(source,pitch*color::H*3/2) };
            if !color::convert(bytes,pitch,bgra) {return Err(io::Error::other("invalid color buffer"));}
            Ok(mapped)
        }
    }

    struct Sample { bytes:u64, decode:u64, draw:u64, ready:Option<u64> }

    fn receive(pid:Option<u32>,mut send:impl FnMut(Sample)->io::Result<()>) -> io::Result<()> {
        let start=Instant::now();
        let mut input=io::stdin().lock();
        let mut output=io::stdout();
        let mut surface=pid.map(window::Window::new);
        let mut data=Vec::new();
        let mut pixels=vec![0;1280*720*4];
        let (mut decoder,mut mode,mut seq)=(None,0,0u32);
        loop {
            let mut head=[0;20];
            if input.read(&mut head[..1])? == 0 {return Ok(());}
            input.read_exact(&mut head[1..])?;
            seq=seq.wrapping_add(1);
            let (codec,len)=packet(&head,seq,mode)?;
            data.resize(len,0);
            input.read_exact(&mut data)?;
            let begin=Instant::now();
            if decoder.is_none() {decoder=Some(Decoder::new(codec)?);mode=codec;}
            let mapped=decoder.as_mut().unwrap().decode(&data,&mut pixels)?;
            let decoded=Instant::now();
            if let Some(target)=surface.as_mut() {
                let shown=target.blit(frame::Size{w:1280,h:720},&pixels);
                let finished=Instant::now();
                send(Sample { bytes:(len+20) as u64, decode:(decoded-begin).as_nanos() as u64,
                     draw:(finished-decoded).as_nanos() as u64,
                     ready:shown.then_some((finished-start).as_micros() as u64) })?;
                output.write_all(&seq.to_le_bytes())?;
                output.flush()?;
            } else {
                // In a local probe there are no SSH channels and no game window.
                // Return timing samples, then the first decoded DIB for visual QA.
                let hw=(mapped-begin).as_nanos() as u64;
                let conversion=(decoded-mapped).as_nanos() as u64;
                output.write_all(&hw.to_le_bytes())?;
                output.write_all(&conversion.to_le_bytes())?;
                if seq==1 { output.write_all(&pixels)?; }
            }
        }
    }

    pub fn run(args:&[String])->io::Result<()> {
        if args == ["--probe"] {return receive(None, |_| Ok(()));}
        let pid=args.get(1).and_then(|s|s.parse::<u32>().ok()).filter(|n|*n!=0);
        if args.len()!=2 || args[0]!="--pid" || pid.is_none() {return Err(io::Error::other("expected --pid number"));}
        let game=window::Game::open(pid.unwrap())?;
        let (tx,rx)=sync_channel(16);
        let worker=std::thread::spawn(move || receive(pid,|s|tx.send(s).map_err(|_|io::ErrorKind::BrokenPipe.into())));
        let (mut bytes,mut missed,mut frames,mut decode,mut draw)=(0u64,0u64,0u64,0u64,0u64);
        let mut times=VecDeque::with_capacity(4096);
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(s) => {
                    bytes += s.bytes;
                    decode += s.decode;
                    draw += s.draw;
                    if let Some(ready)=s.ready {
                        if times.len()==4096 {times.pop_front();}
                        frames+=1;
                        times.push_back(ready);
                    } else {missed+=1;}
                }
                Err(RecvTimeoutError::Disconnected) => {
                    worker.join().map_err(|_|io::Error::other("video thread failed"))??;
                    if game.running()? {return Err(io::Error::other("early video EOF"));}
                    break;
                }
                Err(RecvTimeoutError::Timeout) => { if !game.running()? {break;} }
            }
        }
        eprintln!(r#"{{"version":1,"frames":{frames},"missed":{missed},"video_bytes":{bytes},"decode_ns":{decode},"blit_ns":{draw},"ready_us":{times:?}}}"#);
        Ok(())
    }
}
fn main()->io::Result<()> {
    let args:Vec<_>=std::env::args().skip(1).collect();
    if args==["--version"] {
        println!("{}",if cfg!(feature="intel-qsv") {"v100-qsv 0.1.0 V265"} else {"v100-video 0.1.0 V264 V265"});
        return Ok(());
    }
    #[cfg(windows)] {app::run(&args)}
    #[cfg(not(windows))] {Err(io::Error::other("requires Windows x64"))}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_guards() {
        let mut head=[0u8;20];
        head[..4].copy_from_slice(b"V265");
        for (dst,n) in head[4..].chunks_exact_mut(4).zip([1u32,1280,720,23004]) {dst.copy_from_slice(&n.to_le_bytes());}
        assert_eq!(packet(&head,1,0).unwrap(),(2,23004));
        assert!(packet(&head,1,1).is_err());
        assert!(packet(&head,2,2).is_err());
        head[8]=42;
        assert!(packet(&head,1,2).is_err());
        head[8]=0;
        head[19]=255;
        assert!(packet(&head,1,2).is_err());
    }
    #[test]
    fn bound_window_size() {
        let size=frame::Size{w:1280,h:720};
        assert_eq!(size.bytes(),3686400);
        assert!(size.accepts(1280,720) && size.accepts(1920,1080));
        assert!(!size.accepts(800,600));
    }
}

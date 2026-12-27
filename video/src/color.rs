//! NV12 video-range BT.601 to a top-down BGRA DIB. SSE2 is in the x64 ABI.
use std::arch::x86_64::*;

pub const W: usize = 1280;
pub const H: usize = 720;

pub fn convert(input: &[u8], pitch: usize, output: &mut [u8]) -> bool {
    if !(W..=4096).contains(&pitch) || input.len() < pitch*H*3/2 || output.len() != 4*W*H {
        return false;
    }
    // Each 2x8 tile reads two 8-byte Y spans and 8 bytes of UV. Each
    // output row consumes exactly 32 bytes. W is a multiple of eight.
    unsafe {
        let zero = _mm_setzero_si128();
        let uv_bias = _mm_set1_epi16(128);
        let y_bias = _mm_set1_epi16(16);
        let mask = _mm_set1_epi16(255);
        let alpha = _mm_set1_epi8(-1);
        for row in (0..H).step_by(2) {
            for x in (0..W).step_by(8) {
                let cp = input.as_ptr().add((H + row/2)*pitch+x);
                let uv = _mm_loadl_epi64(cp.cast());
                let u = _mm_sub_epi16(_mm_and_si128(uv,mask),uv_bias);
                let v = _mm_sub_epi16(_mm_srli_epi16::<8>(uv),uv_bias);
                let u = _mm_unpacklo_epi16(u,u);
                let v = _mm_unpacklo_epi16(v,v);
                let b = _mm_mullo_epi16(u,_mm_set1_epi16(129));
                let g = _mm_add_epi16(_mm_mullo_epi16(u,_mm_set1_epi16(-25)),
                                      _mm_mullo_epi16(v,_mm_set1_epi16(-52)));
                let r = _mm_mullo_epi16(v,_mm_set1_epi16(102));
                for j in row..row+2 {
                    let yp = _mm_loadl_epi64(input.as_ptr().add(j*pitch+x).cast());
                    let y = _mm_sub_epi16(_mm_unpacklo_epi8(yp,zero),y_bias);
                    let y = _mm_add_epi16(_mm_mullo_epi16(y,_mm_set1_epi16(74)),
                                 _mm_add_epi16(_mm_srai_epi16::<1>(y),_mm_set1_epi16(32)));
                    let color = |c| _mm_packus_epi16(_mm_srai_epi16::<6>(_mm_adds_epi16(y,c)),zero);
                    let bg = _mm_unpacklo_epi8(color(b),color(g));
                    let ra = _mm_unpacklo_epi8(color(r),alpha);
                    let out = output.as_mut_ptr().add((j*W+x)*4);
                    _mm_storeu_si128(out.cast(),_mm_unpacklo_epi16(bg,ra));
                    _mm_storeu_si128(out.add(16).cast(),_mm_unpackhi_epi16(bg,ra));
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padded_nv12_matches_scalar_bt601() {
        let pitch = W+256;
        let mut yuv = vec![0u8;pitch*H*3/2];
        let mut x = 533u32;
        for value in &mut yuv {
            x=x.wrapping_mul(1664525).wrapping_add(1013904223);
            *value = (x>>24) as u8;
        }
        let mut dst = vec![0;4*W*H];
        assert!(!convert(&yuv[..H*pitch],pitch,&mut dst));
        assert!(!convert(&yuv,usize::MAX,&mut dst));
        assert!(convert(&yuv,pitch,&mut dst));
        for row in 0..H {
            for col in 0..W {
                let uv=(H+row/2)*pitch+(col&!1);
                let y = 298*(yuv[row*pitch+col] as i32-16)+128;
                let u = yuv[uv] as i32-128;
                let v = yuv[uv+1] as i32-128;
                let i=(row*W+col)*4;
                for (offset,refval) in [y+516*u,y-100*u-208*v,y+409*v].iter().enumerate() {
                    let actual=dst[i+offset] as i32;
                    assert!((actual-(refval>>8).clamp(0,255)).abs()<=1);
                }
                assert_eq!(dst[i+3],255);
            }
        }
    }
}

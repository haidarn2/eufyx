//! Does Windows' AAC decoder MFT take AAC-ELD (eufy's ASC F8 F0 30 00, 16 kHz mono)? And does FDK decode it?
//! Encodes a 440 Hz tone as raw AAC-ELD with FDK, then offers it to both.

use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;

fn main() {
    // ELD frames from FDK's encoder.
    let enc = fdk_aac::enc::Encoder::new(fdk_aac::enc::EncoderParams {
        bit_rate: fdk_aac::enc::BitRate::Cbr(32000),
        sample_rate: 16000,
        transport: fdk_aac::enc::Transport::Raw,
        channels: fdk_aac::enc::ChannelMode::Mono,
        audio_object_type: fdk_aac::enc::AudioObjectType::Mpeg4EnhancedLowDelay,
    })
    .expect("encoder");
    let info = enc.info().expect("info");
    let asc = &info.confBuf[..info.confSize as usize];
    println!("FDK ELD encoder: frame {} samples, ASC {:02X?}", info.frameLength, asc);
    let n = info.frameLength as usize;
    let mut frames = Vec::new();
    let mut t = 0usize;
    for _ in 0..100 {
        let pcm: Vec<i16> = (0..n).map(|i| ((((t + i) as f64) * 440.0 * 2.0 * std::f64::consts::PI / 16000.0).sin() * 8000.0) as i16).collect();
        t += n;
        let mut out = vec![0u8; 2048];
        let r = enc.encode(&pcm, &mut out).expect("encode");
        if r.output_size > 0 {
            frames.push(out[..r.output_size].to_vec());
        }
    }
    println!("{} ELD frames, first {} bytes", frames.len(), frames[0].len());

    // eufy's ASC F8 F0 30 00 is ELD, 16 kHz, mono, frameLengthFlag=1 (480-sample frames); this encoder makes
    // 512-sample frames (F8 F0 20 00), so decode with its own ASC, and check eufy's is accepted too.
    let mut eufy = fdk_aac::dec::Decoder::new(fdk_aac::dec::Transport::Raw);
    println!("FDK accepts eufy's ASC: {:?}", eufy.config_raw(&[0xF8, 0xF0, 0x30, 0x00]).is_ok());
    let mut dec = fdk_aac::dec::Decoder::new(fdk_aac::dec::Transport::Raw);
    dec.config_raw(asc).expect("config");
    let mut pcm = vec![0i16; 4096];
    let mut energy = 0f64;
    let mut ok = 0;
    for f in &frames {
        dec.fill(f).unwrap();
        if dec.decode_frame(&mut pcm).is_ok() {
            ok += 1;
            let n = dec.decoded_frame_size();
            energy += pcm[..n].iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / n as f64;
        }
    }
    let si = dec.stream_info();
    println!("FDK decode: {ok}/{} frames, {} Hz x {}, frame {} samples, rms {:.0}", frames.len(), si.sampleRate, si.numChannels, si.frameSize, (energy / ok.max(1) as f64).sqrt());

    // Windows' AAC decoder MFT.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
        let mft: IMFTransform = CoCreateInstance(&CLSID_MSAACDecMFT, None, CLSCTX_INPROC_SERVER).expect("MS AAC decoder");
        for (label, asc, profile) in [("AAC-LC 16k mono", vec![0x14u8, 0x08], 0x29u32), ("AAC-ELD (eufy ASC)", vec![0xF8, 0xF0, 0x30, 0x00], 0xFE)] {
            let t = MFCreateMediaType().unwrap();
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).unwrap();
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC).unwrap();
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 16000).unwrap();
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 1).unwrap();
            t.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0).unwrap();
            t.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, profile).unwrap();
            let mut ud = vec![0u8; 12];
            ud[2..4].copy_from_slice(&(profile as u16).to_le_bytes());
            ud.extend_from_slice(&asc);
            t.SetBlob(&MF_MT_USER_DATA, &ud).unwrap();
            match mft.SetInputType(0, &t, 0) {
                Ok(()) => println!("MS AAC decoder MFT: {label}: input type accepted"),
                Err(e) => println!("MS AAC decoder MFT: {label}: REJECTED ({e})"),
            }
        }
    }
}

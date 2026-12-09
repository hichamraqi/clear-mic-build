// Isolated non-device comparison harness. Not shipped or invoked by the GUI.
#[path="../src/bin/win/clock.rs"]mod clock;
fn main()->anyhow::Result<()>{
 let a:Vec<String>=std::env::args().collect();let mut r=hound::WavReader::open(&a[1])?;let sp=r.spec();anyhow::ensure!(sp.channels==1&&sp.sample_rate==48000,"fixture format");let samples:Vec<f32>=r.samples::<i16>().map(|s|s.map(|v|v as f32/32768.)).collect::<Result<_,_>>()?;
 let mut p=clear_mic::Processor::new()?;let mut c=clock::Clock::new(false).map_err(anyhow::Error::msg)?;let mut w=hound::WavWriter::create(&a[2],hound::WavSpec{channels:1,sample_rate:48000,bits_per_sample:32,sample_format:hound::SampleFormat::Float})?;let mut out=[0.;480];
 for ch in samples.chunks(480){let mut x=[0.;480];x[..ch.len()].copy_from_slice(ch);p.process(&x,&mut out,false)?;c.push(&out,1440).map_err(anyhow::Error::msg)?;while c.pop(&mut out){for s in out{w.write_sample(s)?;}}}w.finalize()?;println!("fixed-simulated-driver-queue=1440 final_clock_ppm={}",c.ppm());Ok(())
}

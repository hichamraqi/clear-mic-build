#![allow(clippy::chunks_exact_to_as_chunks)] // measurement tool, legacy style; see docs/lint-allow-list.md
use clear_mic::{Processor,FRAME};use std::time::Instant;
fn main()->anyhow::Result<()>{
 let args:Vec<String>=std::env::args().collect();
 if args.get(1).map(String::as_str)==Some("limiter"){
  let input=std::fs::read(&args[2])?;let mut l=clear_mic::limiter::Limiter::new();let mut bytes=Vec::with_capacity(input.len());
  for b in input.chunks_exact(8){bytes.extend_from_slice(&l.process(f64::from_le_bytes(b.try_into()?)).to_le_bytes());}std::fs::write(&args[3],bytes)?;return Ok(())
 }
 let init=Instant::now();let mut p=Processor::new()?;let startup=init.elapsed().as_secs_f64();
 if args.get(1).map(String::as_str)==Some("bench"){
  let seconds=args.get(2).and_then(|s|s.parse::<usize>().ok()).unwrap_or(30);anyhow::ensure!((1..=60).contains(&seconds),"Internal benchmark limited to1through60seconds");let mut peak=0.0f32;let paced=args.get(3).map(String::as_str)==Some("paced");
  let mut times=Vec::with_capacity(seconds*100);let mut frame=[0f32;FRAME];let mut out=[0f32;FRAME];let begin=Instant::now();
  for n in 0..seconds*100 {for (i,x) in frame.iter_mut().enumerate(){let t=(n*FRAME+i) as f32/48000.;*x=0.1*(t*900.).sin()+0.003*(t*6137.).sin();}let t=Instant::now();p.process(&frame,&mut out,true)?;anyhow::ensure!(out.iter().all(|v|v.is_finite()&&v.abs()<=0.890001),"Native DSP finite/peak invariant failed");for v in out{peak=peak.max(v.abs());}times.push(t.elapsed().as_secs_f64()*1000.);if paced{let deadline=begin+std::time::Duration::from_millis((n as u64+1)*10);std::thread::sleep(deadline.saturating_duration_since(Instant::now()));}}
  println!("finite_peak_check=1 peak_max={peak:.7}");let elapsed=begin.elapsed().as_secs_f64();let count=times.len();let sum:f64=times.iter().sum();times.sort_by(f64::total_cmp);println!("startup_s={startup:.3} wall_s={elapsed:.3} frame_mean_ms={:.4} p95_ms={:.4} p99_ms={:.4} max_ms={:.4} frames_over_10ms={} frames={} paced={} platform={}",sum/count as f64,times[count*95/100],times[count*99/100],times[count-1],times.iter().filter(|&&t|t>10.).count(),count,paced,std::env::consts::OS);return Ok(())
 }
 let mut r=hound::WavReader::open(&args[1])?;let spec=r.spec();anyhow::ensure!(spec.sample_rate==48000&&spec.channels==1,"Need 48kHz mono PCM16");
 let samples:Vec<f32>=if spec.sample_format==hound::SampleFormat::Float{r.samples::<f32>().collect::<Result<Vec<_>,_>>()?}else{r.samples::<i16>().map(|x|x.map(|v|v as f32/32768.)).collect::<Result<Vec<_>,_>>()?};let outspec=hound::WavSpec{channels:1,sample_rate:48000,bits_per_sample:32,sample_format:hound::SampleFormat::Float};let mut w=hound::WavWriter::create(&args[2],outspec)?;
 let dynamics=args.get(3).map(String::as_str)!=Some("raw");let mut times=Vec::new();let all=Instant::now();
 for chunk in samples.chunks(FRAME){let mut x=[0.;FRAME];x[..chunk.len()].copy_from_slice(chunk);let mut y=[0.;FRAME];let t=Instant::now();p.process(&x,&mut y,dynamics)?;times.push(t.elapsed().as_secs_f64()*1000.);for s in y.iter().take(chunk.len()){w.write_sample(*s)?;}}
 w.finalize()?;let elapsed=all.elapsed().as_secs_f64();let count=times.len();let sum:f64=times.iter().sum();times.sort_by(f64::total_cmp);
 println!("startup_s={startup:.3} audio_s={:.3} wall_s={elapsed:.3} frame_mean_ms={:.4} p95_ms={:.4} p99_ms={:.4} max_ms={:.4} frames_over_10ms={} frames={} paced=false platform={}",samples.len() as f64/48000.,sum/count as f64,times[count*95/100],times[count*99/100],times[count-1],times.iter().filter(|&&t|t>10.).count(),count,std::env::consts::OS);Ok(())
}

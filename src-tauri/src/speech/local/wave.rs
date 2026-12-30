//! 校验 Pico 浮点采样并编码为完整的单声道 PCM WAV。

/// Pico 固定输出 24 kHz。
const RATE: usize = 24_000;
/// 每段最大 120 秒，模型的时长张量超过这个范围时拒绝输出。
pub(super) const MAX_SEGMENT_SAMPLES: usize = RATE * 120;
/// 标准 PCM WAV 头部占用的字节数。
pub(super) const HEADER_BYTES: usize = 44;
/// 5 毫秒能量窗，同时限定边缘淡变长度。
const WINDOW: usize = RATE / 200;
/// 起音前保留的 50 毫秒。
const ATTACK_PAD: usize = RATE / 20;
/// 延续实验对应 0.001 RMS 的起音阈值。
const ATTACK_ENERGY: f32 = WINDOW as f32 * 0.001 * 0.001;
/// 超过此峰值时保持波形比例并对整段衰减。
const PEAK_LIMIT: f32 = 0.98;
/// 长文本分段之间保留 150 毫秒停顿。
pub(super) const GAP_BYTES: usize = RATE * 15 / 100 * 2;
/// Pico 声码器每个时长帧生成 25 毫秒采样。
const SAMPLES_PER_FRAME: usize = 600;
/// 非法、无声与超长的输出均应终止整个请求。
const INVALID_WAVE: &str = "本地语音模型返回了无效、无声或超长的音频。";

/// 裁去结束符多余帧，保留一帧和此前的语音。追加已校验的 PCM 数据。
pub(super) fn append(wav: &mut Vec<u8>, samples: &[f32], durations: &[i64]) -> Result<(), String> {
    if samples.is_empty() || samples.len() > MAX_SEGMENT_SAMPLES {
        return Err(INVALID_WAVE.into());
    }
    let total = durations.iter().try_fold(0usize, |sum, &frames| {
        sum.checked_add(usize::try_from(frames).ok()?)
    });
    if total.and_then(|frames| frames.checked_mul(SAMPLES_PER_FRAME)) != Some(samples.len()) {
        return Err("Pico 模型的时长与波形长度不符。".into());
    }
    let tail_frames = usize::try_from(*durations.last().ok_or(INVALID_WAVE)?)
        .map_err(|_| INVALID_WAVE)?
        .saturating_sub(1);
    let end = samples.len() - tail_frames * SAMPLES_PER_FRAME;
    // 量化前校验原始输出，包括将被裁去的首尾，避免隐藏模型异常。
    if samples.iter().any(|sample| !sample.is_finite()) {
        return Err(INVALID_WAVE.into());
    }
    append_pcm(wav, &samples[..end])
}

/// 相邻两个 5 毫秒窗须达到能量阈值，排除孤立脉冲。
fn onset(samples: &[f32]) -> usize {
    let mut previous = 0;
    for (index, window) in samples.chunks_exact(WINDOW).enumerate() {
        let (energy, count) = window.iter().fold((0.0, 0), |(energy, count), &x| {
            (energy + x * x, count + usize::from(x.abs() >= 0.0005))
        });
        let active = if energy >= ATTACK_ENERGY && count >= WINDOW / 2 {
            count
        } else {
            0
        };
        // 两窗的有效样本须多于一整窗，排除恰好跨窗的 5 毫秒孤立脉冲。
        if active + previous > WINDOW {
            return ((index - 1) * WINDOW).saturating_sub(ATTACK_PAD);
        }
        previous = active;
    }
    0
}

/// 保留低幅度原声，削减超峰并在实际边界进行最多 5 毫秒淡变。
fn append_pcm(wav: &mut Vec<u8>, samples: &[f32]) -> Result<(), String> {
    let samples = &samples[onset(samples)..];
    let peak = samples
        .iter()
        .fold(0f32, |peak, &sample| peak.max(sample.abs()));
    if peak == 0.0 || samples.len() < 3 {
        return Err(INVALID_WAVE.into());
    }
    let gain = (PEAK_LIMIT / peak).min(1.0);
    let fade_frames = WINDOW.min(samples.len() / 2) - 1;
    let bytes = samples.len().checked_mul(2).ok_or(INVALID_WAVE)?;
    let len = wav.len().checked_add(bytes).ok_or(INVALID_WAVE)?;
    if len - 8 > u32::MAX as usize {
        return Err(INVALID_WAVE.into());
    }

    let mut audible = false;
    wav.try_reserve(bytes).map_err(|_| INVALID_WAVE)?;
    for (index, &sample) in samples.iter().enumerate() {
        let edge = index.min(samples.len() - 1 - index);
        let fade = if edge < fade_frames {
            edge as f32 / fade_frames as f32
        } else {
            1.0
        };
        let pcm = (sample * gain * fade * i16::MAX as f32).round() as i16;
        audible |= pcm != 0;
        wav.extend_from_slice(&pcm.to_le_bytes());
    }
    if !audible {
        wav.truncate(len - bytes);
        return Err(INVALID_WAVE.into());
    }
    Ok(())
}

/// 写入采样规格和已验证的 RIFF 长度。
pub(super) fn finish(mut wav: Vec<u8>) -> Result<Vec<u8>, String> {
    if wav.len() <= HEADER_BYTES {
        return Err(INVALID_WAVE.into());
    }
    let riff_size = u32::try_from(wav.len() - 8).map_err(|_| INVALID_WAVE)?;
    let data_size = u32::try_from(wav.len() - HEADER_BYTES).map_err(|_| INVALID_WAVE)?;
    wav[..4].copy_from_slice(b"RIFF");
    wav[4..8].copy_from_slice(&riff_size.to_le_bytes());
    wav[8..16].copy_from_slice(b"WAVEfmt ");
    for (index, value) in [16, 0x0001_0001, RATE as u32, RATE as u32 * 2, 0x0010_0002]
        .into_iter()
        .enumerate()
    {
        let offset = 16 + index * 4;
        wav[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    wav[36..40].copy_from_slice(b"data");
    wav[40..44].copy_from_slice(&data_size.to_le_bytes());
    Ok(wav)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 解码 PCM 样本，验证声道、采样率和数据边界。
    fn decode(wav: &[u8]) -> Vec<i16> {
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize,
            wav.len() - 8
        );
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(&wav[16..24], &[16, 0, 0, 0, 1, 0, 1, 0]);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 24_000);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 48_000);
        assert_eq!(&wav[32..40], b"\x02\0\x10\0data");
        assert_eq!(
            u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize,
            wav.len() - 44
        );
        wav[44..]
            .chunks_exact(2)
            .map(|value| i16::from_le_bytes(value.try_into().unwrap()))
            .collect()
    }

    #[test]
    /// PCM-01/02/03：验证格式、线性衰减、负峰和正常响度。
    fn preserves_gain_unless_peak_exceeds_limit() {
        for amplitude in [0.3_f32, 0.98, 1.025, -1.2] {
            let mut input = vec![amplitude; SAMPLES_PER_FRAME];
            input[180] = amplitude / 2.0;
            let mut wav = vec![0; HEADER_BYTES];
            append(&mut wav, &input, &[1]).unwrap();
            let output = decode(&finish(wav).unwrap());
            assert_eq!(input.len(), output.len());
            assert_eq!(output[0], 0);
            assert_eq!(output[input.len() - 1], 0);
            let expected = amplitude.clamp(-PEAK_LIMIT, PEAK_LIMIT) * i16::MAX as f32;
            assert!((output[150] as f32 - expected).abs() <= 1.0);
            assert!((output[180] as f32 - expected / 2.0).abs() <= 1.0);
        }
    }

    #[test]
    /// PCM-04：异常张量不能追加字节，之后合法波形可以正常编码。
    fn rejects_invalid_wave_and_recovers() {
        let mut wav = vec![0; HEADER_BYTES];
        for samples in [
            vec![],
            vec![0.0; SAMPLES_PER_FRAME],
            vec![f32::NAN; SAMPLES_PER_FRAME],
            vec![f32::INFINITY; SAMPLES_PER_FRAME],
            vec![f32::NEG_INFINITY; SAMPLES_PER_FRAME],
            vec![1.0; SAMPLES_PER_FRAME - 1],
            vec![1.0; MAX_SEGMENT_SAMPLES + 1],
            vec![f32::MIN_POSITIVE; SAMPLES_PER_FRAME],
        ] {
            assert!(append(&mut wav, &samples, &[1]).is_err());
            assert_eq!(wav.len(), HEADER_BYTES);
        }
        assert!(append(&mut wav, &[0.1; SAMPLES_PER_FRAME], &[-1]).is_err());
        append(&mut wav, &[0.25; SAMPLES_PER_FRAME], &[1]).unwrap();
        assert!(finish(wav).is_ok());
    }

    #[test]
    /// PCM-05：保留短音的余量，排除脉冲后准确定位持续起音。
    fn preserves_onset_padding() {
        let mut samples = vec![0.0; RATE / 2];
        samples[3 * WINDOW / 2..5 * WINDOW / 2].fill(0.3);
        assert_eq!(onset(&samples), 0);
        samples[RATE * 3 / 10..].fill(0.005);
        assert_eq!(onset(&samples), RATE / 4);

        let mut short = vec![0.0; WINDOW * 8];
        short[WINDOW * 4..].fill(0.005);
        assert_eq!(onset(&short), 0);
    }
}

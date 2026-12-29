"""Makes assets/follow.bin, the small network src/follow.rs hears speech sounds with.

    python tools/follow/make.py <work folder> assets/follow.bin tests/fixtures/reading.wav

It learns from synthetic speech only: Smart setup's text and sentences from four public domain books,
read by the 1013 voices of two Piper models that were trained on open recordings:
    en_US-libritts-high: trained from scratch on LibriTTS (CC BY 4.0)
    en_GB-vctk-medium: VCTK (CC BY 4.0), started from a voice of Hi-Fi TTS (CC BY 4.0)
Both are at huggingface.co/rhasspy/piper-voices, the books at gutenberg.org. Piper says how long it
spoke each sound, so nothing has to be labelled. The .wav is the text read by a voice the network
doesn't learn from, for follow.rs's tests. Needs torch with a GPU, piper-tts, onnx and soxr; about an
hour and 2 GB in the work folder.
"""
import multiprocessing as mp, pathlib, random, re, sys, urllib.request, wave
import numpy as np

PASSAGE = ("Some days start slowly. I sip my coffee, check the schedule, and see what's waiting for us. "
           "Six messages, a missed call, and a song stuck in my head since Sunday. "
           "So let's get started: say hello, share the plan, and keep it simple.")
VOICES = {'libritts': ('en_US/libritts/high/en_US-libritts-high.onnx', 904, 8, 1),
          'vctk': ('en_GB/vctk/medium/en_GB-vctk-medium.onnx', 109, 30, 3)} # voices, sentences and texts each
BOOKS = [11, 16, 55, 1661]

# The sounds as src/follow.rs numbers them, silence first, and eSpeak's symbols that count as one of them.
SOUNDS = ' iɪɛæaɑɔʌɜʊupbtdkgfvθðszʃʒhmnŋlɹwj'
SAME = dict(zip('ᵻeɒoəɐɚɾʔʉɡr', 'ɪɛɑɔʌʌɜdtugɹ'))

RATE = 16000
HOP, WINDOW, BANDS = 160, 512, 32 # 10 ms, 32 ms; follow.rs takes the same at 48 kHz
SETTLE = 300 # the running mean's length in hops
LATE = 3 # the network answers this many steps (of two hops) after the sound
HIDDEN = 64


def fetch(url, path):
    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        urllib.request.urlretrieve(url, path)
    return path


def sentences(work):
    out = []
    for b in BOOKS:
        text = fetch(f'https://www.gutenberg.org/cache/epub/{b}/pg{b}.txt', work / f'{b}.txt').read_text('utf-8-sig')
        text = re.split(r'\*\*\* (?:START|END) OF.*', text)[1]
        text = text.replace('’', "'").replace('‘', "'").replace('_', '')
        for s in re.split(r'(?<=[.!?;])["”\']?\s+', re.sub(r'\s+', ' ', re.sub(r'\n\s*\n', '. ', text))):
            s = s.strip(' "“”\'')
            if 4 <= len(s.split()) <= 18 and re.fullmatch(r"[A-Za-z ,;:'.!?-]+", s) and not s.isupper():
                out.append(s)
    return out


def labels(chunk, audio, rate):
    """Which sound each hop is. Pauses are where nothing is heard between words."""
    kinds, ends, at, waiting = [], [], 0, 0
    for a in chunk.phoneme_alignments:
        n, mine = a.num_samples, [SAME.get(c, c) for c in a.phoneme]
        mine = [c for c in mine if c in SOUNDS[1:]]
        at += n
        if mine: # with the stress mark before it
            for i, c in enumerate(mine):
                kinds.append(SOUNDS.index(c)), ends.append(at - n * (len(mine) - 1 - i) // len(mine))
        elif a.phoneme in 'ˈˌ':
            pass
        elif a.phoneme in 'ː\u0303\u0329' and kinds:
            ends[-1] = at
        else:
            kinds.append(-1), ends.append(at)
    t = (np.arange(len(audio) * RATE // rate // HOP) + 0.5) * HOP * rate / RATE
    out = np.array(kinds)[np.searchsorted(ends, t, side='right').clip(0, len(ends) - 1)]
    half = rate // 100
    level = np.array([np.sqrt(np.mean(audio[max(0, int(x) - half):int(x) + half] ** 2)) for x in t])
    quiet = level < 0.02 * np.quantile(level, 0.9)
    known = np.flatnonzero((out >= 0) | quiet)
    out[(out < 0) & quiet] = 0
    unsure = np.flatnonzero(out < 0)
    out[unsure] = out[known[np.abs(known[None] - unsure[:, None]).argmin(1)]] if len(known) else 0
    return out.astype(np.uint8)


def one_thread():
    """Each of the pool's processes keeps to one core."""
    import onnxruntime
    plain = onnxruntime.SessionOptions

    def options():
        o = plain()
        o.intra_op_num_threads = 1
        return o
    onnxruntime.SessionOptions = options


loaded = {}


def speak(job):
    """One voice's sentences, at 0.65 to 1.5 times its usual length."""
    import soxr
    from piper_tts import PiperVoice, SynthesisConfig
    work, name, voice, texts = job
    out = work / 'speech' / f'{name}{voice}.npz'
    if out.exists():
        return
    if name not in loaded:
        loaded[name] = PiperVoice.load(work / f'{name}.onnx', include_alignments=True)
    audio, kinds, rng = [], [], random.Random(f'{name}{voice}')
    for text in texts:
        slow = SynthesisConfig(speaker_id=voice, length_scale=np.exp(rng.uniform(np.log(0.65), np.log(1.5))))
        for c in loaded[name].synthesize(text, slow, include_alignments=True):
            if c.phoneme_alignments:
                a = soxr.resample(c.audio_float_array, c.sample_rate, RATE)
                k = labels(c, c.audio_float_array, c.sample_rate)
                audio.append((a[:len(k) * HOP] * 32767).astype(np.int16)), kinds.append(k)
    np.savez(out, audio=np.concatenate(audio), kinds=np.concatenate(kinds), ends=np.cumsum([len(k) for k in kinds]))


def speech(work):
    (work / 'speech').mkdir(parents=True, exist_ok=True)
    all_, rng, jobs = sentences(work), random.Random(1), []
    for name, (path, voices, each, passages) in VOICES.items():
        for end in ('', '.json'):
            fetch(f'https://huggingface.co/rhasspy/piper-voices/resolve/main/en/{path}{end}', work / f'{name}.onnx{end}')
        jobs += [(work, name, v, rng.sample(all_, each) + [PASSAGE] * passages) for v in range(voices)]
    print(len(all_), 'sentences,', len(jobs), 'voices')
    rng.shuffle(jobs)
    with mp.Pool(12, one_thread) as pool:
        for i, _ in enumerate(pool.imap_unordered(speak, jobs)):
            if i % 50 == 0:
                print(i, flush=True)


def filters(warp=1.0):
    """Triangles evenly spaced in mel from 100 to 7500 Hz. A warp moves them as another throat would."""
    ends = 2595 * np.log10(1 + np.array([100, 7500]) / 700)
    edges = 700 * (10 ** (np.linspace(*ends, BANDS + 2) / 2595) - 1) * warp
    f, lo, mid, hi = np.arange(WINDOW // 2 + 1)[:, None] * RATE / WINDOW, edges[:-2], edges[1:-1], edges[2:]
    return np.minimum((f - lo) / (mid - lo), (hi - f) / (hi - mid)).clip(0).astype(np.float32)


def settle(hops):
    """Row t: how much each hop so far counts in the running mean after hop t."""
    w = np.zeros((hops, hops), np.float32)
    for t in range(hops):
        w[t] = w[t - 1] * (1 - 1 / min(t + 1, SETTLE))
        w[t, t] = 1 / min(t + 1, SETTLE)
    return w


def train(work, out, steps=12000, batch=64, hops=1200):
    import torch
    from torch import nn
    from torch.fft import irfft, rfft
    torch.manual_seed(1)
    rng, gpu = np.random.default_rng(1), torch.device('cuda')
    audio, kinds, voices, at = [], [], [], 0
    for path in sorted((work / 'speech').glob('*.npz')):
        z = np.load(path)
        audio.append(z['audio']), kinds.append(z['kinds'])
        voices.append(at + np.concatenate([[0], z['ends']]))
        at = voices[-1][-1]
    # the last hop is the pause that goes between sentences
    audio = torch.from_numpy(np.concatenate(audio + [np.zeros(HOP, np.int16)])).to(gpu).view(-1, HOP)
    kinds = torch.from_numpy(np.concatenate(kinds + [np.zeros(1, np.uint8)])).to(gpu)
    print(f'{len(voices)} voices, {at * HOP / RATE / 3600:.1f} hours', flush=True)

    def talk(voices):
        """Sentences of one voice per row, with pauses; half of them come in at some point in the middle."""
        rows = np.full((batch, hops), -1)
        for row in rows:
            v, at = voices[rng.integers(len(voices))], -rng.integers(600) if rng.random() < 0.5 else 0
            while at < hops:
                at += int(rng.exponential(50) if rng.random() < 0.8 else rng.uniform(100, 400))
                i = rng.integers(len(v) - 1)
                s = np.arange(v[i], v[i + 1])[max(0, -at):max(0, hops - at)]
                row[max(0, at):max(0, at) + len(s)] = s
                at += v[i + 1] - v[i]
        rows = torch.from_numpy(rows).to(gpu)
        return audio[rows].flatten(1).float() / 32768, kinds[rows].long()

    n = hops * HOP + WINDOW
    hz = torch.fft.rfftfreq(n, 1 / RATE, device=gpu)
    octave = torch.log2(hz.clamp(50) / 50) / 7.33 * 9.999 # 0 at 50 Hz to 10 at 8 kHz

    def uni(lo, hi, *more):
        return lo + (hi - lo) * torch.rand(batch, *(more or (1,)), device=gpu)

    def color(spread, tilt):
        """A random smooth response per row."""
        knots = torch.randn(batch, 11, device=gpu) * spread + uni(*tilt) * torch.arange(11, device=gpu) / 10
        i = octave.long()
        return 10 ** ((knots[:, i] * (1 - octave + i) + knots[:, i + 1] * (octave - i)) / 20)

    def rms(x):
        return x.square().mean(1, keepdim=True).sqrt() + 1e-9

    def noise(tilt):
        x = irfft(rfft(torch.randn(batch, n, device=gpu)) * color(6, tilt), n)
        return x / rms(x)

    t = torch.arange(n, device=gpu) / RATE

    def room(x, k):
        """The same voice through another mic, in a room, with noise, thumps, breaths and somebody else's talk, at any level."""
        x = nn.functional.pad(x, (0, WINDOW))
        tail = torch.randn(batch, n, device=gpu) * torch.exp(-6.9 * t / uni(0.1, 0.8)) * (t < 0.8)
        tail = tail / tail.square().sum(1, keepdim=True).sqrt() * 10 ** (uni(-25, 2) / 20) * (uni(0, 1) < 0.6)
        tail[:, 0] += 1
        eq = color(4, (-12, 12)) * torch.sigmoid((hz - uni(-200, 250)) / 25)
        eq = eq * torch.where(uni(0, 1) < 0.25, torch.sigmoid((uni(3400, 8000) - hz) / 100), 1)
        x = irfft(rfft(x) * rfft(tail) * eq, n)
        x = x / rms(x) * (k > 0).float().mean(1, keepdim=True).sqrt() # the talking alone is at 0 dB
        sway = irfft(rfft(torch.randn(batch, n, device=gpu)) * (hz < 3), n)
        x = x + noise((-60, 10)) * torch.exp(0.5 * sway / rms(sway) * (uni(0, 1) < 0.3)) * 10 ** (-uni(3, 50) / 20)
        # a fan or the mic's own gain goes up or down
        since = (t - uni(0, 12)) * torch.where(uni(0, 1) < 0.5, 1, -1)
        x = x + noise((-40, 10)) * torch.sigmoid(since / uni(0.002, 0.3)) * 10 ** (-uni(3, 45) / 20) * (uni(0, 1) < 0.4)
        for _ in range(3):
            since = t - uni(-3, 12)
            shape = torch.where(since < 0, torch.exp(since / uni(0.001, 0.08)), torch.exp(-since / uni(0.005, 0.25)))
            x = x + noise((-40, 10)) * shape * 10 ** (uni(-25, 6) / 20)
        x = x + x.roll(1, 0) * 10 ** (-uni(12, 30) / 20) * (uni(0, 1) < 0.15)
        hum = sum(torch.sin(2 * np.pi * k * torch.where(uni(0, 1) < 0.5, 50, 60) * t + k) / k for k in (1, 2, 3, 5, 7))
        x = x + hum * 10 ** (-uni(0, 40) / 20) * (uni(0, 1) < 0.2)
        # a gate in the mic or its driver: next to nothing or nothing at all between the words
        gate = nn.functional.max_pool1d((k > 0).float()[:, None], 17, 1, 8)
        gate = nn.functional.pad(gate, (0, 4), mode='replicate')
        gate = nn.functional.interpolate(gate, (hops + 4) * HOP, mode='linear')[:, 0, :n]
        x = x * torch.where(uni(0, 1) < 0.15, gate.clamp(10 ** (-uni(1, 7))), 1)
        # the mic starts with nothing at all, some time before the talking
        first = (k > 0).float().argmax(1, keepdim=True) * HOP / RATE
        x = x * ((t >= first * uni(0, 1)) | (uni(0, 1) < 0.6))
        return x * 10 ** (uni(-75, -12) / 20)

    window = torch.hann_window(WINDOW, device=gpu)
    warps = torch.from_numpy(np.stack([filters(w) for w in np.linspace(0.84, 1.18, 18)])).to(gpu)
    straight = torch.from_numpy(filters()).to(gpu)[None].expand(batch, -1, -1)
    mean = torch.from_numpy(settle(hops)).to(gpu)

    def features(x, bank):
        x = x[:, :hops * HOP + WINDOW - HOP].unfold(1, WINDOW, HOP)
        p = (rfft(x * window).abs() / window.sum()).square() @ bank
        p = torch.log(p + 1e-12)
        return ((p - mean @ p) / 3).clamp(-3, 3).view(batch, hops // 2, 2 * BANDS)

    class Net(nn.Module):
        def __init__(self):
            super().__init__()
            self.gru = nn.GRU(2 * BANDS, HIDDEN, 2, batch_first=True)
            self.out = nn.Linear(HIDDEN, len(SOUNDS))

        def forward(self, x):
            return self.out(self.gru(x)[0])

    def loss(y, k):
        """Step t answers for the hops around step t - LATE."""
        y, k = y[:, LATE:].flatten(0, 1), k[:, 2::2][:, :hops // 2 - LATE].flatten()
        return nn.functional.cross_entropy(y, k), (y.argmax(1) == k)[k > 0].float().mean()

    net = Net().to(gpu)
    print(sum(p.numel() for p in net.parameters()), 'weights', flush=True)
    opt = torch.optim.AdamW(net.parameters(), 3e-3, weight_decay=0.01)
    pace = torch.optim.lr_scheduler.OneCycleLR(opt, 3e-3, steps, pct_start=0.1)
    kept, seen = voices[::40], [v for i, v in enumerate(voices) if i % 40]
    for step in range(steps):
        x, k = talk(seen)
        e, _ = loss(net(features(room(x, k), warps[torch.randint(len(warps), (batch,))])), k)
        opt.zero_grad(), e.backward()
        nn.utils.clip_grad_norm_(net.parameters(), 1.0)
        opt.step(), pace.step()
        if step % 500 == 499:
            with torch.no_grad():
                x, k = talk(kept)
                x = nn.functional.pad(x, (0, WINDOW))
                was = loss(net(features(x + 1e-4 * torch.randn_like(x), straight)), k)
            print(step + 1, f'loss {e:.3f}, voices it does not know: {was[0]:.3f}, {was[1]:.0%} of sounds right', flush=True)

    # 8 bits a weight: each table's step, then the table
    share = torch.bincount(kinds[:-1].long(), minlength=len(SOUNDS)).float()
    share[0] = share.sum() * 0.25 # with the pauses put in
    with open(out, 'wb') as f:
        for p in [*net.parameters(), torch.log(share / share.sum())]:
            p = p.detach().cpu().numpy()
            step = np.float32(np.abs(p).max() / 127)
            f.write(step.tobytes() + np.round(p / step).astype(np.int8).tobytes())
    torch.save(net.state_dict(), work / 'net.pt')


def reading(work, out):
    z = np.load(work / 'speech' / 'libritts0.npz') # the first one train() keeps out
    with wave.open(out, 'wb') as f:
        f.setnchannels(1), f.setsampwidth(2), f.setframerate(RATE)
        f.writeframes(z['audio'][z['ends'][-4] * HOP:].tobytes()) # the text's three sentences come last


if __name__ == '__main__':
    work, weights, wav = pathlib.Path(sys.argv[1]), *sys.argv[2:]
    speech(work)
    train(work, weights)
    reading(work, wav)

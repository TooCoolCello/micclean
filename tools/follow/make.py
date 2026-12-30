"""Makes assets/follow.bin, the small network src/follow.rs hears speech sounds with.

    python tools/follow/make.py <work folder> assets/follow.bin

It learns from real people reading: 240 of the 251 readers (93 hours) of LibriSpeech's train-clean-100
(CC BY 4.0, openslr.org/12), with where each sound starts and ends (LibriSpeech Alignments, CC BY 4.0),
both as packed at huggingface.co/datasets/gilkeyio/librispeech-alignments. The chances in follow.rs were
tuned on its dev-clean part, which this leaves alone. Needs torch with a GPU, pyarrow and soundfile;
about 1.5 hours, 20 GB in the work folder and 12 GB of memory. The one in the app met the empty rooms and
the keys only in 3000 more steps at the end, at a third of the pace.

tests/fixtures/reading.wav, for follow.rs's tests, is no real person: voice 0 of Piper's
en_US-libritts-high (huggingface.co/rhasspy/piper-voices) reading Smart setup's text.
"""
import io, pathlib, pickle, queue, sys, threading, urllib.request
import numpy as np

PART = 'https://huggingface.co/datasets/gilkeyio/librispeech-alignments/resolve/main/data/train_clean_100-%05d-of-00014.parquet'

# The sounds as src/follow.rs numbers them, silence first, and what the alignments call them.
SOUNDS = ' iɪɛæaɑɔʌɜʊupbtdkgfvθðszʃʒhmnŋlɹwj'
ARPA = dict(p.split(':') for p in (
    'AA:ɑ AE:æ AH:ʌ AO:ɔ AW:aʊ AY:aɪ B:b CH:tʃ D:d DH:ð EH:ɛ ER:ɜ EY:ɛɪ F:f G:g HH:h IH:ɪ IY:i JH:dʒ K:k L:l M:m '
    'N:n NG:ŋ OW:ɔʊ OY:ɔɪ P:p R:ɹ S:s SH:ʃ T:t TH:θ UH:ʊ UW:u V:v W:w Y:j Z:z ZH:ʒ').split())

RATE = 16000
HOP, WINDOW, BANDS = 160, 512, 32 # 10 ms, 32 ms; follow.rs takes the same at 48 kHz
SETTLE = 300 # the running mean's length in hops
LATE = 3 # the network answers this many hops after the sound
HIDDEN = 192


def sentence(row):
    """Who reads it, the audio in whole hops, which sound each hop is, and the hops each word goes from and to."""
    import soundfile
    x, rate = soundfile.read(io.BytesIO(row['audio']['bytes']), dtype='int16')
    assert rate == RATE
    sounds = [(p['start'], p['end'], ARPA.get(p['phoneme'].rstrip('012'))) for p in row['phonemes']]
    words = [(w['start'], w['end']) for w in row['words'] if w['word']]
    if any('unk' in w['word'].lower() for w in row['words']) or any(s[2] is None for s in sounds):
        return
    hops = len(x) // HOP
    kinds = np.zeros(hops, np.uint8)
    hop = lambda s: int(np.ceil(s * 100 - 0.5))
    for start, end, sound in sounds:
        for i, c in enumerate(sound): # a diphthong is two
            step = (end - start) / len(sound)
            kinds[hop(start + step * i):hop(start + step * (i + 1))] = SOUNDS.index(c)
    cuts = [(max(0, int(s * 100) - 1), min(hops, int(np.ceil(e * 100)) + 1)) for s, e in words]
    return row['id'].split('-')[0], x[:hops * HOP], kinds, cuts


def speech(work):
    import pyarrow.parquet as pq
    if (work / 'sentences.pkl').exists():
        return
    work.mkdir(parents=True, exist_ok=True)
    kinds, sentences, at = [], [], 0
    with open(work / 'audio.raw', 'wb') as audio:
        for part in range(14):
            path = work / f'{part}.parquet'
            if not path.exists():
                urllib.request.urlretrieve(PART % part, work / 'part')
                (work / 'part').rename(path)
            for rows in pq.ParquetFile(path).iter_batches(64):
                for who, x, k, cuts in filter(None, map(sentence, rows.to_pylist())):
                    audio.write(x.tobytes()), kinds.append(k), sentences.append((who, at, len(k), cuts))
                    at += len(k)
            print(part, len(sentences), 'sentences', flush=True)
    np.save(work / 'kinds.npy', np.concatenate(kinds))
    (work / 'sentences.pkl').write_bytes(pickle.dumps(sentences))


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


def train(work, out, steps=18000, batch=64, hops=1200):
    import torch
    from torch import nn
    from torch.fft import irfft, rfft
    torch.manual_seed(1)
    rng, gpu = np.random.default_rng(1), torch.device('cuda')
    audio = np.memmap(work / 'audio.raw', np.int16, 'r').reshape(-1, HOP)
    kinds = np.load(work / 'kinds.npy')
    readers = {}
    for who, *rest in pickle.loads((work / 'sentences.pkl').read_bytes()):
        readers.setdefault(who, []).append(rest)
    readers = [readers[who] for who in sorted(readers)]
    kept, seen = readers[::25], [r for i, r in enumerate(readers) if i % 25]
    print(f'{len(seen)} readers, {len(kinds) / 360000:.0f} hours', flush=True)
    fade = np.linspace(0, 1, 80, dtype=np.float32)

    def talk(readers):
        """One reader per row: sentences read on, or word by word with pauses. Half of them come in in the middle."""
        x, k = np.zeros((batch, hops, HOP), np.float32), np.zeros((batch, hops), np.int64)
        for x_, k_ in zip(x, k):
            mine, at = readers[rng.integers(len(readers))], -int(rng.integers(600)) if rng.random() < 0.5 else 0
            single = rng.random() < 0.4
            while at < hops:
                start, length, cuts = mine[rng.integers(len(mine))]
                if single:
                    at += int(rng.exponential(60))
                    i = rng.integers(len(cuts))
                    parts = [(a, b, int(rng.exponential(30)) + 3) for a, b in cuts[i:i + 12]]
                else:
                    parts = [(0, length, int(rng.exponential(50) if rng.random() < 0.8 else rng.uniform(100, 400)))]
                for a, b, pause in parts:
                    at += pause
                    lo, hi = max(0, -at), min(b - a, hops - at)
                    if hi > lo:
                        s = audio[start + a + lo:start + a + hi].astype(np.float32) / 32768
                        if single and lo == 0:
                            s.reshape(-1)[:80] *= fade
                        if single and hi == b - a:
                            s.reshape(-1)[-80:] *= fade[::-1]
                        x_[at + lo:at + hi], k_[at + lo:at + hi] = s, kinds[start + a + lo:start + a + hi]
                    at += b - a
        return torch.from_numpy(x).flatten(1), torch.from_numpy(k)

    ready = queue.Queue(6)

    def fill():
        for _ in range(steps):
            ready.put(talk(seen))
    threading.Thread(target=fill).start()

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
        # now and then there is nobody: without that it takes some noises for talk
        there = uni(0, 1) > 0.15
        x, k = x * there, k * there
        sway = irfft(rfft(torch.randn(batch, n, device=gpu)) * (hz < 3), n)
        x = x + noise((-60, 10)) * torch.exp(0.5 * sway / rms(sway) * (uni(0, 1) < 0.3)) * 10 ** (-uni(3, 50) / 20)
        # a fan or the mic's own gain goes up or down
        since = (t - uni(0, 12)) * torch.where(uni(0, 1) < 0.5, 1, -1)
        x = x + noise((-40, 10)) * torch.sigmoid(since / uni(0.002, 0.3)) * 10 ** (-uni(3, 45) / 20) * (uni(0, 1) < 0.4)
        for _ in range(3):
            since = t - uni(-3, 12)
            shape = torch.where(since < 0, torch.exp(since / uni(0.001, 0.08)), torch.exp(-since / uni(0.005, 0.25)))
            x = x + noise((-40, 10)) * shape * 10 ** (uni(-25, 6) / 20)
        # keys, clicks and knocks, up to eight a second
        hits = (torch.rand(batch, n, device=gpu) < uni(0, 8) / RATE) * 10 ** (uni(-30, 6, n) / 20)
        fall = torch.exp(-t / uni(0.001, 0.08)) * (t < 0.5)
        x = x + noise((-40, 20)) * irfft(rfft(hits, 2 * n) * rfft(fall, 2 * n), 2 * n)[:, :n] * (uni(0, 1) < 0.3)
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
        return x * 10 ** (uni(-75, -12) / 20), k

    window = torch.hann_window(WINDOW, device=gpu)
    warps = torch.from_numpy(np.stack([filters(w) for w in np.linspace(0.84, 1.18, 18)])).to(gpu)
    straight = torch.from_numpy(filters()).to(gpu)[None].expand(batch, -1, -1)
    mean = torch.from_numpy(settle(hops)).to(gpu)

    def features(x, bank):
        x = x[:, :hops * HOP + WINDOW - HOP].unfold(1, WINDOW, HOP)
        p = (rfft(x * window).abs() / window.sum()).square() @ bank
        p = torch.log(p + 1e-12)
        return ((p - mean @ p) / 3).clamp(-3, 3)

    class Net(nn.Module):
        def __init__(self):
            super().__init__()
            self.gru = nn.GRU(BANDS, HIDDEN, 2, batch_first=True, dropout=0.1)
            self.out = nn.Linear(HIDDEN, len(SOUNDS))

        def forward(self, x):
            return self.out(self.gru(x)[0])

    def loss(y, k):
        y, k = y[:, LATE:].flatten(0, 1), k[:, :-LATE].flatten()
        return nn.functional.cross_entropy(y, k), (y.argmax(1) == k)[k > 0].float().mean()

    net = Net().to(gpu)
    print(sum(p.numel() for p in net.parameters()), 'weights', flush=True)
    opt = torch.optim.AdamW(net.parameters(), 3e-3, weight_decay=0.01)
    pace = torch.optim.lr_scheduler.OneCycleLR(opt, 3e-3, steps, pct_start=0.1)
    test = [t.to(gpu) for t in talk(kept)]
    for step in range(steps):
        x, k = (t.to(gpu) for t in ready.get())
        with torch.no_grad():
            x, k = room(x, k)
            f = features(x, warps[torch.randint(len(warps), (batch,))])
        e, _ = loss(net(f), k)
        opt.zero_grad(), e.backward()
        nn.utils.clip_grad_norm_(net.parameters(), 1.0)
        opt.step(), pace.step()
        if step % 500 == 499:
            net.eval()
            with torch.no_grad():
                x = nn.functional.pad(test[0], (0, WINDOW))
                was = loss(net(features(x + 1e-4 * torch.randn_like(x), straight)), test[1])
            net.train()
            print(step + 1, f'loss {e:.3f}, readers it does not know: {was[0]:.3f}, {was[1]:.0%} of sounds right', flush=True)

    # 8 bits a weight: each table's step, then the table
    share = np.bincount(kinds, minlength=len(SOUNDS)).astype(np.float64)
    share[0] = share[1:].sum() / 3 # with the pauses put in
    with open(out, 'wb') as f:
        for p in [*(p.detach().cpu().numpy() for p in net.parameters()), np.log(share / share.sum()).astype(np.float32)]:
            step = np.float32(np.abs(p).max() / 127)
            f.write(step.tobytes() + np.round(p / step).astype(np.int8).tobytes())


if __name__ == '__main__':
    work = pathlib.Path(sys.argv[1])
    speech(work)
    train(work, sys.argv[2], *map(int, sys.argv[3:]))

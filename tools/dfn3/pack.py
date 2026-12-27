"""Writes assets/dfn3.bin, the DeepFilterNet 3 (low latency) weights the way src/dfn.rs reads them.

    python tools/dfn3/pack.py DeepFilterNet3_ll_onnx.tar.gz assets/dfn3.bin

The archive is models/DeepFilterNet3_ll_onnx.tar.gz of github.com/Rikorose/DeepFilterNet, tag v0.5.6
(MIT or Apache-2.0). Needs numpy and onnx. Tables are little endian, in the order Net::new takes
them, each padded to 64 bytes.
"""
import io, sys, tarfile
import numpy as np, onnx
from onnx import numpy_helper

# Whole-number steps per unit of a GRU's input and state: encoder, band decoder (2), filter decoder (3).
STEPS = [1024, 512, 512, 512, 512, 512]
# An input waits until its column would move the gates by this much (rms), per GRU: upper bits for the
# input and the state, then the lower bits. The table is tuned on noisy speech and singing for the error
# against the original model per byte read. The factors under it are how far that can be stretched before
# it can be heard: on 315 clips of talking and singing they cost no more than 0.02 PESQ and no notes, for
# 30% less time. Past them it breaks: the band decoder at 60 (hiss stays), the filter decoder at 300.
WAIT = np.array([
    [1.51e-5, 2.01e-5, 7.25e-5, 1.79e-5],
    [3.38e-4, 1.45e-3, 3.22e-4, 6.89e-4],
    [1.41e-3, 1.22e-3, 5.99e-4, 3.97e-4],
    [3.46e-5, 7.49e-5, 8.84e-6, 7.50e-5],
    [1.07e-4, 1.36e-4, 1.09e-4, 1.21e-4],
    [8.41e-5, 1.04e-4, 6.02e-5, 8.32e-5],
]) * np.array([[50], [15], [15], [100], [100], [100]])

def load(archive):
    """Every weight by graph and by the output it's used for: .w and .b, a GRU's W, R and B."""
    w = {}
    with tarfile.open(archive) as tar:
        for n in ('enc', 'erb_dec', 'df_dec'):
            name = next(m for m in tar.getnames() if m.endswith(f'{n}.onnx'))
            g = onnx.load(io.BytesIO(tar.extractfile(name).read())).graph
            v = {t.name: numpy_helper.to_array(t) for t in g.initializer}
            for nd in g.node:
                if nd.op_type == 'Constant':
                    v.update({nd.output[0]: numpy_helper.to_array(a.t) for a in nd.attribute if a.name == 'value'})
            grus = 0
            for nd in g.node:
                i = [v.get(x) for x in nd.input]
                key = f"{n}.{nd.output[0].strip('/').replace('/', '_')}"
                if nd.op_type in ('Conv', 'ConvTranspose'):
                    w[key + '.w'] = i[1]
                    if len(i) > 2 and i[2] is not None:
                        w[key + '.b'] = i[2]
                elif nd.op_type == 'Einsum':
                    w[f'{n}.{nd.input[1]}'] = i[1]
                elif nd.op_type == 'MatMul':
                    w[key + '.w'] = i[1]
                elif nd.op_type == 'GRU':
                    for name, x in zip('WRB', i[1:4]):
                        w[f'{n}.gru{grus}.{name}'] = x[0]
                    grus += 1
                elif nd.op_type == 'Add':
                    w.update({key + '.b': x for x in i if x is not None})
    return w

W = load(sys.argv[1])
out = bytearray()

def put(a, ty=np.float32):
    out.extend(np.ascontiguousarray(a, ty).tobytes())
    out.extend(bytes(-len(out) % 64))

def mat(w):
    """[in][out] as a Mat: inputs of up to 8191 times an output's weights together still fit an i32."""
    w = np.pad(w, ((0, len(w) % 2), (0, 0)))
    s = np.maximum(np.abs(w).max(0) / 32767, np.abs(w).sum(0) / 262000) + 1e-30
    put(s)
    put(np.round(w / s).reshape(-1, 2, w.shape[1]).transpose(0, 2, 1), np.int16)

def groups(k, pad=0):
    for w in W[k]:
        mat(np.pad(w, ((0, 0), (0, pad))))

def taps(k):
    """Depthwise: [frame and bin][64], the older frame first."""
    put(W[k + '.w'][:, 0].transpose(1, 2, 0).reshape(-1, 64))

def mix(k):
    mat(W[k + '.w'][:, :, 0, 0].T)
    put(W[k + '.b'])

def skip(k):
    put(W[k + '.w'][:, 0, 0, 0])
    put(W[k + '.b'])

def one(x):
    """A lone float: its table is 16 of them."""
    put(np.repeat(x, 16))

def gru(name, steps, wait):
    # rows: new state from x, update gate, reset gate, new state from h. ONNX has update, reset, new.
    w, r, b = (W[f'{name}.{k}'] for k in 'WRB')
    m = np.zeros((2048, 1024))
    m[:512, :512], m[512:1536, :512] = w[1024:], w[:1024]
    m[512:1536, 512:], m[1536:, 512:] = r[:1024], r[1024:]
    # 12-bit weights: m[row][col] = q * s[row] * t[col], with t evening out rows and columns
    t = np.ones(1024)
    for _ in range(20):
        s = np.abs(m / t).max(1)
        t = np.maximum(np.sqrt(t * np.abs(m / s[:, None]).max(0)), 1e-2)
    t /= np.exp(np.log(t).mean())
    s = np.abs(m / t).max(1) / (127 * 16 + 7)
    q = np.round(m / t / s[:, None])
    upper = np.floor((q + 8) / 16)
    lower = q - upper * 16
    put(np.round(np.concatenate([b[1024:1536], b[:1024] + b[1536:2560], b[2560:]]) * steps / s), np.int32)
    put(s / steps)
    put(t * steps)
    sides = lambda m: [m[a:a + 1536, a:a + 512] for a in (0, 512)]
    waits = []
    for part, th in ((upper * 16, wait[:2]), (lower, wait[2:])):
        rms = [np.sqrt(((c * s[a:a + 1536, None]) ** 2).mean(0) + 1e-20) for a, c in zip((0, 512), sides(part))]
        waits.append([np.clip(np.round(th * steps / r) - 1, 0, 16383) for th, r in zip(th, rms)])
    put(waits, np.int16)
    put([c.T for c in sides(upper)], np.int8)
    # plus 8, two to a byte: 32 rows in the low halves, the next 32 in the high ones
    put([[p[:, 0] + 8 + (p[:, 1] + 8) * 16 for p in c.T.reshape(512, -1, 2, 32)] for c in sides(lower)], np.uint8)

# encoder
mat(W['enc.erb_conv0_1_Conv_output_0.w'][:, 0].transpose(1, 2, 0).reshape(-1, 64))
put(W['enc.erb_conv0_1_Conv_output_0.b'])
for a, b in (('1_1_Conv', '1_2_Conv'), ('2_Conv', '2_Conv_1'), ('3_1_Conv', '3_2_Conv')):
    taps(f'enc.erb_conv{a}_output_0')
    mix(f'enc.erb_conv{b}_output_0')
# df_conv0: 3x3 on the real part for 32 channels and on the imaginary part for 32, then a mix: one matrix
d, p = W['enc.df_conv0_1_Conv_output_0.w'][:, 0], W['enc.df_conv0_2_Conv_output_0.w'][:, :, 0, 0]
mat(np.stack([(p[:, o:o + 32] * d[o:o + 32, i, j]).sum(1) for o in (0, 32) for i in range(3) for j in range(3)]))
put(W['enc.df_conv0_2_Conv_output_0.b'])
taps('enc.df_conv1_Conv_output_0')
mix('enc.df_conv1_Conv_1_output_0')
groups('enc.df_fc_emb.0.weight')
groups('enc.emb_gru.linear_in.0.weight')
gru('enc.gru0', STEPS[0], WAIT[0])
groups('enc.emb_gru.linear_out.0.weight')
put(W['enc.lsnr_fc_0_MatMul_output_0.w'][:, 0])
one(W['enc.lsnr_fc_0_Add_output_0.b'])
# band decoder
groups('erb_dec.emb_gru.linear_in.0.weight')
gru('erb_dec.gru0', STEPS[1], WAIT[1])
gru('erb_dec.gru1', STEPS[2], WAIT[2])
groups('erb_dec.emb_gru.linear_out.0.weight')
skip('erb_dec.conv3p_0_Conv_output_0')
taps('erb_dec.convt3_Conv_output_0')
mix('erb_dec.convt3_Conv_1_output_0')
skip('erb_dec.conv2p_Conv_output_0')
taps('erb_dec.convt2_0_ConvTranspose_output_0')
mix('erb_dec.convt2_1_Conv_output_0')
skip('erb_dec.conv1p_Conv_output_0')
taps('erb_dec.convt1_ConvTranspose_output_0')
mix('erb_dec.convt1_Conv_output_0')
skip('erb_dec.conv0p_Conv_output_0')
put(W['erb_dec.conv0_out_1_Conv_output_0.w'][0].transpose(1, 2, 0).reshape(-1, 64))
one(W['erb_dec.conv0_out_1_Conv_output_0.b'])
# filter decoder
groups('df_dec.df_gru.linear_in.0.weight')
for i in range(3):
    gru(f'df_dec.gru{i}', STEPS[3 + i], WAIT[3 + i])
groups('df_dec.df_skip.weight')
groups('df_dec.df_out.0.weight', 4)

with open(sys.argv[2], 'wb') as f:
    f.write(out)
print(len(out), 'bytes')

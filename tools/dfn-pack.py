"""Packs the weights of DeepFilterNet 3 into assets/voice/dfn3.bin: half floats, in the order and layout that crates/dsp/src/net.rs reads.

python tools/dfn-pack.py <folder with enc.onnx, erb_dec.onnx and df_dec.onnx> <output>
The folder is DeepFilterNet3_onnx.tar.gz from https://github.com/Rikorose/DeepFilterNet/tree/main/models (MIT or Apache 2.0).
Needs numpy and onnx.
"""
import sys

import numpy as np
import onnx
from onnx import numpy_helper

folder, out = sys.argv[1:]
parts = []


def graph(name):
    g = onnx.load(f"{folder}/{name}.onnx").graph
    values = {i.name: numpy_helper.to_array(i) for i in g.initializer}
    values.update({n.output[0]: numpy_helper.to_array(n.attribute[0].t) for n in g.node if n.op_type == "Constant"})
    weights = lambda n: [values[i] for i in n.input[1:] if i in values]
    ops = {}
    for n in g.node:
        ops.setdefault(n.op_type, []).append((n.output[0], weights(n)))
    return ops


def add(*arrays):
    parts.extend(np.ascontiguousarray(a).ravel() for a in arrays)


def pointwise(w, b):
    add(w[:, :, 0, 0].T, b)  # input first, so that one input is added to all outputs in a row


def gru(w, r, b, *_):
    add(w[0].T, r[0].T, b[0].reshape(2, -1))


def named(ops, kind, name):
    return next(w for o, w in ops[kind] if name in o)


enc, erb, df = graph("enc"), graph("erb_dec"), graph("df_dec")

c = [w for _, w in enc["Conv"]]
add(c[0][0][:, 0].transpose(1, 2, 0), c[0][1])  # time, frequency, channel
for i in (1, 3, 5):
    add(c[i][0][:, 0, 0].T)
    pointwise(*c[i + 1])
add(c[7][0][:, 0].transpose(1, 2, 0))
pointwise(*c[8])
add(c[9][0][:, 0, 0].T)
pointwise(*c[10])
add(named(enc, "Einsum", "df_fc_emb")[0], named(enc, "Einsum", "linear_in")[0])
gru(*enc["GRU"][0][1])
add(named(enc, "Einsum", "linear_out")[0], enc["MatMul"][0][1][0], named(enc, "Add", "lsnr_fc")[0])

add(named(erb, "Einsum", "linear_in")[0])
for _, w in erb["GRU"]:
    gru(*w)
add(named(erb, "Einsum", "linear_out")[0])
convs = [(o, w) for o, w in erb["Conv"]]
up = erb["ConvTranspose"]
find = lambda name: next(w for o, w in convs if name in o)
for skip, wide, point in (
    ("conv3p", find("/convt3/Conv_output"), find("/convt3/Conv_1")),
    ("conv2p", up[0][1], find("/convt2/1/")),
    ("conv1p", up[1][1], find("/convt1/Conv")),
):
    s = find(skip)
    add(s[0][:, 0, 0, 0], s[1], wide[0][:, 0, 0].T)
    pointwise(*point)
s, last = find("conv0p"), find("conv0_out")
add(s[0][:, 0, 0, 0], s[1], last[0][0, :, 0].T, last[1])

add(named(df, "Einsum", "linear_in")[0])
for _, w in df["GRU"]:
    gru(*w)
add(named(df, "Einsum", "df_skip")[0])
c = [w for _, w in df["Conv"]]
add(c[0][0][..., 0].transpose(2, 0, 1))  # time, output, input
pointwise(*c[1])
add(named(df, "Einsum", "df_out")[0])

x = np.concatenate(parts)
assert np.isfinite(x.astype(np.float16)).all()
x.astype("<f2").tofile(out)
print(len(x), "weights")

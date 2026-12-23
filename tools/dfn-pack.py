"""Packs the weights of DeepFilterNet 3, low latency version, for crates/dsp/src/net.rs.

Usage: dfn-pack.py <folder with enc.onnx, erb_dec.onnx and df_dec.onnx> <out.bin>
The folder comes from DeepFilterNet3_ll_onnx.tar.gz in https://github.com/Rikorose/DeepFilterNet (MIT or Apache 2.0).
Layout: the matrices of the recurrent layers as i8, one after the other, then everything else as little endian half floats
in the order in which net.rs reads it, with one scale for each row of those matrices among it."""
import sys

import numpy as np
import onnx
from onnx import numpy_helper

folder, out = sys.argv[1:]
small, large = [], []


def graph(name):
    g = onnx.load(f"{folder}/{name}.onnx").graph
    values = {i.name: numpy_helper.to_array(i) for i in g.initializer}
    values.update({n.output[0]: numpy_helper.to_array(n.attribute[0].t) for n in g.node if n.op_type == "Constant"})
    ops = {}
    for n in g.node:
        ops.setdefault(n.op_type, []).append((n.output[0], [values[i] for i in n.input if i in values]))
    return ops


def add(*arrays):
    small.extend(np.ascontiguousarray(a).ravel() for a in arrays)


def across(w):
    """One weight per channel, for time and frequency."""
    add(w[:, 0].transpose(1, 2, 0))


def point(w, b):
    """Input first, so that one input is added to all outputs in a row."""
    add(w[:, :, 0, 0].T, b)


def gru(w, r, b, *_):
    for m in (w[0], r[0]):
        scale = np.abs(m).max(1) / 127
        large.append(np.round(m / scale[:, None]).astype("i1"))
        add(scale)
    add(b[0])


def named(ops, kind, name):
    return next(w for o, w in ops[kind] if name in o)


enc, erb, df = graph("enc"), graph("erb_dec"), graph("df_dec")

c = [w for _, w in enc["Conv"]]
across(c[0][0]), add(c[0][1])
for i in range(1, len(c), 2):
    across(c[i][0]), point(*c[i + 1])
add(named(enc, "Einsum", "df_fc_emb")[0], named(enc, "Einsum", "linear_in")[0])
gru(*enc["GRU"][0][1])
add(named(enc, "Einsum", "linear_out")[0])

add(named(erb, "Einsum", "linear_in")[0])
for _, w in erb["GRU"]:
    gru(*w)
add(named(erb, "Einsum", "linear_out")[0])
up = [w for _, w in erb["ConvTranspose"]]
for skip, wide, mix in (
    ("/conv3p/", named(erb, "Conv", "/convt3/Conv_output"), named(erb, "Conv", "/convt3/Conv_1")),
    ("/conv2p/", up[0], named(erb, "Conv", "/convt2/")),
    ("/conv1p/", up[1], named(erb, "Conv", "/convt1/")),
):
    s = named(erb, "Conv", skip)
    add(s[0], s[1]), across(wide[0]), point(*mix)
s, last = named(erb, "Conv", "/conv0p/"), named(erb, "Conv", "/conv0_out/")
add(s[0], s[1], last[0][0].transpose(1, 2, 0), last[1])

add(named(df, "Einsum", "linear_in")[0])
for _, w in df["GRU"]:
    gru(*w)
add(named(df, "Einsum", "df_skip")[0])
wide, mix = [w for _, w in df["Conv"]]
add(wide[0][..., 0].transpose(2, 0, 1)), point(*mix)
add(named(df, "Einsum", "df_out")[0])

small = np.concatenate(small).astype("<f2")
assert np.isfinite(small).all()
with open(out, "wb") as f:
    for m in large:
        f.write(m.tobytes())
    f.write(small.tobytes())
print(sum(m.size for m in large), "small numbers,", small.size, "half floats")

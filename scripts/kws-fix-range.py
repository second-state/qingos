#!/usr/bin/env python3
# 唤醒词模型（ADR 0071）出镜像前改一次：tract 算错步长为负的 Range 的形状，载不进 sherpa-onnx 的 kws-zipformer。
#   Range(s, l, -1) 写成 s - Range(0, s - l, 1)。改完 onnxruntime 跑的结果不变。试验见 docs/research/wake-word-2026-12-06.md。
#   要 onnx 和 numpy：python3 scripts/kws-fix-range.py 原来的.onnx 改好的.onnx
#   tract 修好这个毛病以后，这个脚本删掉。
import sys, onnx, numpy as np
from onnx import helper, numpy_helper
src, dst = sys.argv[1:3]
m=onnx.load(src); g=m.graph
const={}
for n in g.node:
    if n.op_type=="Constant": const[n.output[0]]=numpy_helper.to_array(n.attribute[0].t)
for i in g.initializer: const[i.name]=numpy_helper.to_array(i)
new=[]; k=0
for n in g.node:
    if n.op_type=="Range" and n.input[2] in const and const[n.input[2]].item()<0:
        d=const[n.input[2]]; assert d.item()==-1, d
        s,l,_=n.input; dt=d.dtype; p=f"/fixrange{k}"; k+=1
        z=numpy_helper.from_array(np.array(0,dtype=dt),p+"_zero"); o=numpy_helper.from_array(np.array(1,dtype=dt),p+"_one")
        g.initializer.extend([z,o])
        new.append(helper.make_node("Sub",[s,l],[p+"_cnt"],name=p+"_cnt"))
        new.append(helper.make_node("Range",[p+"_zero",p+"_cnt",p+"_one"],[p+"_r"],name=p+"_range"))
        new.append(helper.make_node("Sub",[s,p+"_r"],[n.output[0]],name=n.name))
    else: new.append(n)
del g.node[:]; g.node.extend(new)
del g.value_info[:]
onnx.checker.check_model(m); onnx.save(m,dst); print(dst,"rewrote",k,"Range nodes")

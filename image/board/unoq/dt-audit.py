#!/usr/bin/env python3
"""对账：板子设备树里每个 compatible，对应的驱动在我们的内核配置里是不是 =y。
在内核源码树里跑（image/out/linux-unoq（退回 qcom-7.2 时是 linux-qcom）），配置在 build-unoq/.config：

    cd image/out/linux-unoq && python3 ../../board/unoq/dt-audit.py

y = 编进去了；M!! = 只是模块（我们不编模块，等于没有）；n!! = 没开；? = 没对上 Kconfig 符号（自己看一眼）。
"""
import re, os, subprocess, sys
root = os.getcwd()
cfg = open('build-unoq/.config').read()
on = set(re.findall(r'^(CONFIG_\w+)=y', cfg, re.M))
mod = set(re.findall(r'^(CONFIG_\w+)=m', cfg, re.M))
# 把板级 dts 和 soc dtsi 展开（cpp），拿到最终的 compatible
dts = 'arch/arm64/boot/dts/qcom/qrb2210-arduino-imola.dts'
pre = subprocess.run(['cpp','-nostdinc','-I','include','-I','arch/arm64/boot/dts','-undef','-x','assembler-with-cpp',dts],capture_output=True,text=True).stdout
# 粗略解析：按节点块找 compatible 和 status
compat = set()
for m in re.finditer(r'compatible\s*=\s*([^;]+);', pre):
    for c in re.findall(r'"([^"]+)"', m.group(1)):
        compat.add(c)
# 找每个 compatible 的驱动文件和 Kconfig 符号
results = {}
for c in sorted(compat):
    r = subprocess.run(['grep','-rl','--include=*.c',f'"{c}"','drivers','sound'],capture_output=True,text=True).stdout.split()
    syms=set()
    for f in r[:6]:
        d=os.path.dirname(f); base=os.path.splitext(os.path.basename(f))[0]
        mk=os.path.join(d,'Makefile')
        if not os.path.exists(mk): continue
        mt=open(mk).read()
        # obj-$(CONFIG_X) += base.o  或者  foo-y += base.o 且 obj-$(CONFIG_X) += foo.o
        for s in re.findall(r'obj-\$\((CONFIG_\w+)\)\s*[+:]?=\s*[^\n]*\b'+re.escape(base)+r'\.o', mt): syms.add(s)
        for comp in re.findall(r'^(\S+)-(?:y|objs)\s*[+:]?=\s*[^\n]*\b'+re.escape(base)+r'\.o', mt, re.M):
            for s in re.findall(r'obj-\$\((CONFIG_\w+)\)\s*[+:]?=\s*[^\n]*\b'+re.escape(comp)+r'\.o', mt): syms.add(s)
    results[c]=(syms, r[:3])
for c,(syms,files) in results.items():
    if not files: st='（没有驱动文件：多半是 dt 绑定/属性名）'
    elif any(s in on for s in syms): st='y  '+','.join(sorted(s for s in syms if s in on))
    elif any(s in mod for s in syms): st='M!! '+','.join(sorted(syms))
    elif syms: st='n!! '+','.join(sorted(syms))
    else: st='?   '+' '.join(files)
    print(f'{st:70} {c}')

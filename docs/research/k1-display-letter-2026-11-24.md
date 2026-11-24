# 给上游 K3 显示系列的作者的信（2026-11-24 发了）

**发了**：2026-11-24 11:46，从 dragon 的 Gmail（`longzhi@gmail.com`，显示的名字是 Zhi Long）发的，dragon 同意以后由 Claude 在 Chrome 里操作，纯文本。
收件人 `codykang.hk@gmail.com`，抄送 `dri-devel@lists.freedesktop.org`、`spacemit@lists.linux.dev`。
标题是 `drm/spacemit: K1 DPU and the K3 display series`：下面草稿里写的是回复他那个系列的附信，实际发的是一封新信。
网页版的 Gmail 里没有原信，回不了，硬写一个 `Re:` 的标题也接不到原来的讨论串上。正文第一句相应改成点出那个系列的名字和版本，别的和下面一样。
两个邮件列表对没订阅的人发的信可能要先过人工审核，不一定马上出现在列表的存档里。还没有回信。

下面是发以前的草稿和说明，留着备查。这封信不带代码，只是打听消息。

目的：我们在本地写了 K1 的显示驱动（`image/board/musepipro/patches/0020`）。K1 的显示控制器和上游在审的 K3 的是同一族、两代布局。
上游多半不收同一族的两个驱动，所以先问清楚三件事：他们有没有做 K1 的计划；要不要得到 K1 的寄存器说明；让他们知道有人在做，免得撞车。
对方不回也没有损失。

发给谁：K3 显示系列的作者 Cody Kang（系列里的发信地址 `codykang.hk@gmail.com`，抄送里另有一个 `codykang@vsit.ai`）。
抄送 `dri-devel@lists.freedesktop.org` 和 `spacemit@lists.linux.dev`：公开问，别人以后搜得到，也更容易有人答。
回的是他那个系列的附信，所以用「回复」发，标题不改。系列在 https://patchwork.kernel.org/series/1217961/ 。

发以前要知道：信里说的寄存器对比是子 agent 读两边源码得出来的，我抽查过一部分。「没上过板子」这句是实话，别删。

---

Subject: Re: [PATCH v3 00/17] drm/spacemit: add SpacemiT K3 display support

Hi Cody,

Thank you for this series.

I have a question about the K1. I work on a device with the K1 (a product
built on the MUSE Pi Pro board) that has a small MIPI DSI panel, and I
would like it to work with a mainline kernel.

I compared the K1 DPU in the vendor kernel with the K3 DPU in your series.
They look like two generations of the same Saturn design:

- The pixel format numbers of the RDMA layers are the same.
- The bits of the pipeline control words are the same (output enable in
  bit 18, the video mode word 0x821).
- The RDMA register block has the same shape, moved by one word.
- The interrupt names are the same.

But the layout is different: the register window is half the size, and the
control, timing, composer and interrupt blocks are at other offsets. The K1
has its timing registers in the output control block, where the K3 has a
separate timing block.

Do you or SpacemiT plan to add the K1 to this driver?

If not, I would like to do it once your series is merged. For now I have a
small local driver for the K1 only, to bring up the panel: one CRTC, one
plane, direct register writes without the command list and the DPU MMU,
plus a driver for the K1 DSI host. It builds but it is not tested on
hardware yet, so I do not send it now. I only want to avoid duplicate work
and to learn which way you prefer:

1. Would a K1 variant fit into your driver, for example with a second
   register map and a second back end next to dpu_saturn_hee.c? In v3 you
   removed the ops table, so I am not sure which structure you want.
2. Is there register documentation for the K1 DPU that can be shared? I
   took several values from the vendor boot loader without knowing what
   they mean.

Thank you,
Long Zhi

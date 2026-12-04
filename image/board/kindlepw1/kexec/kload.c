/* Load a zImage (with appended DTB) through the kexec module's /dev/kexec.
 * Usage: kload <image> [initrd] [-s a|b] [-e]     -e: start it now.  kload -e: start a loaded image.
 * -s: tell the new kernel which slot it starts from. The device tree in the image has "qing.slot=a" in
 *     bootargs; kload overwrites that one letter in memory. The image file is not changed.
 * The initrd goes to INITRD_ADDR. The DTB must already name that address and the size. */
#define KEXEC_LOAD  (0x45584543 - 1)
#define KEXEC_EXEC  0x45584543
#define KEXEC_ARCH_ARM (40 << 16)
#define LOAD_ADDR 0x70008000UL
#define INITRD_ADDR 0x74000000UL

struct seg { void *buf; unsigned long bufsz; unsigned long mem; unsigned long memsz; };
struct args { unsigned long entry; unsigned long nr; struct seg *segs; unsigned long flags; };

int main(int argc, char **argv)
{
	int fd, k, n, run = 0;
	char *buf;
	unsigned long size = 0, cap = 32UL << 20;
	struct seg s[2];
	struct args a;
	const char *img = 0, *rd = 0, *slot = 0;
	static const char mark[] = "qing.slot=";
	unsigned long i, hits = 0;
	char *rbuf;
	unsigned long rsize = 0, rcap = 96UL << 20;

	for (n = 1; n < argc; n++) {
		if (!strcmp(argv[n], "-e")) run = 1;
		else if (!strcmp(argv[n], "-s") && n + 1 < argc) slot = argv[++n];
		else if (!img) img = argv[n]; else rd = argv[n];
	}
	k = open("/dev/kexec", O_RDWR);
	if (k < 0) { printf("open /dev/kexec failed: %d\n", errno); return 1; }
	if (img) {
		fd = open(img, O_RDONLY);
		if (fd < 0) { printf("open %s failed: %d\n", img, errno); return 1; }
		buf = mmap(0, cap, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
		if (buf == MAP_FAILED) { printf("mmap failed\n"); return 1; }
		while ((n = read(fd, buf + size, cap - size)) > 0) size += n;
		close(fd);
		if (slot && (slot[0] == 'a' || slot[0] == 'b') && !slot[1]) {
			for (i = 0; i + sizeof(mark) <= size; i++) {
				if (!memcmp(buf + i, mark, sizeof(mark) - 1)) { buf[i + sizeof(mark) - 1] = slot[0]; hits++; }
			}
			printf("slot %s: patched %lu place(s)\n", slot, hits);
			if (!hits) { printf("the image has no qing.slot= in its device tree\n"); return 1; }
		}
		s[0].buf = buf; s[0].bufsz = size; s[0].mem = LOAD_ADDR; s[0].memsz = (size + 4095) & ~4095UL;
		a.entry = LOAD_ADDR; a.nr = 1; a.segs = s; a.flags = KEXEC_ARCH_ARM;
		if (rd) {
			fd = open(rd, O_RDONLY);
			if (fd < 0) { printf("open %s failed: %d\n", rd, errno); return 1; }
			rbuf = mmap(0, rcap, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
			if (rbuf == MAP_FAILED) { printf("mmap failed\n"); return 1; }
			while ((n = read(fd, rbuf + rsize, rcap - rsize)) > 0) rsize += n;
			close(fd);
			s[1].buf = rbuf; s[1].bufsz = rsize; s[1].mem = INITRD_ADDR; s[1].memsz = (rsize + 4095) & ~4095UL;
			a.nr = 2;
			printf("initrd %lu bytes at 0x%lx\n", rsize, INITRD_ADDR);
		}
		n = ioctl(k, KEXEC_LOAD, &a);
		printf("loaded %lu bytes at 0x%lx: rc=%d errno=%d\n", size, LOAD_ADDR, n, n ? errno : 0);
		if (n) return 1;
	}
	if (run) {
		syscall(__NR_sync);
		n = ioctl(k, KEXEC_EXEC, 0);
		printf("exec returned: rc=%d errno=%d\n", n, errno);
		return 1;
	}
	return 0;
}

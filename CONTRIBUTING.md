# Contributing to QingOS

English · [中文](CONTRIBUTING.zh-CN.md)

Thank you for your interest in QingOS. This page tells you how to report a problem and how to send a change.

## Before you start

- Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). It shows how the system is built.
- The decisions are in [docs/adr/](docs/adr/). Each file name states the decision. Before you change a design, read its record.
- The names of things are in [CONTEXT.md](CONTEXT.md). One thing has one name.

These documents are in Chinese. You can write issues and pull requests in English or in Chinese.

## Report a problem

Open an issue on GitHub. Tell us:

- the version or the commit,
- the machine (for example `qemu`, `desk`, `handheld`) and the CPU architecture,
- what you did, what you expected and what you saw.

Do not put a model key, a Wi-Fi password or a private link in an issue or in a log.
For a security problem, do not open an issue. See [SECURITY.md](SECURITY.md).

## Send a change

1. For a large change, open an issue first. Then we can agree on the design before you write the code.
2. Make the change on a branch. Keep one pull request to one subject.
3. Run the checks:

   ```sh
   cargo test --workspace && cargo clippy --workspace
   python3 scripts/boundary-lint.py && python3 scripts/log-lint.py && python3 scripts/language-lint.py
   ./demo-day.sh
   ```

   GitHub also runs two workflows on each pull request: `boot` and `unoq`. They build the image and start it in QEMU.
   They do not run `clippy`, the three lint scripts or `demo-day.sh`. Thus run those on your computer.
4. If you change the image, the kernel, the init process, the network or the updates, also run the tests for that part. The list is in [image/README.md](image/README.md).
5. Open the pull request. Say why the change is necessary and what you tested. If you did not test on hardware, say so.

## Rules of the code

- **The runtime does not know the words of an app.** Words such as "light" or "flight" belong in `apps/`. `scripts/boundary-lint.py` checks this.
- **Logs are in English.** Text from a person stays as it is. `scripts/log-lint.py` checks this.
- **No keys and no private links in the repository or in logs.** Look at `git diff` before you commit.
- **A new feature is tested in QEMU first.** The image follows features that are tested.
- **A design decision gets a record.** Add a file to `docs/adr/`. Its name states the decision.
- Commit messages say why. We write them in Chinese. English is also accepted.

## License of your contribution

QingOS is licensed under the Apache License, Version 2.0.
When you send a contribution, you agree that it has the same license (section 5 of the license). We do not ask for a separate agreement.

Patches for the Linux kernel and for U-Boot keep the license of those projects. See [NOTICE](NOTICE).

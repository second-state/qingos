FROM ubuntu:18.04
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    gcc make bison flex libc6-dev bc python python-dev swig libssl-dev curl bzip2 ca-certificates && rm -rf /var/lib/apt/lists/*

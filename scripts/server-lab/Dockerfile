FROM rust:1.96.1-trixie
RUN apt-get update && apt-get install -y --no-install-recommends openssh-server ripgrep tmux git \
    && rm -f /etc/ssh/ssh_host_* && mkdir -p /run/sshd \
    && useradd -m -s /bin/bash tester

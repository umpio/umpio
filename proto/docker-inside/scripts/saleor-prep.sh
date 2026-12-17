#!/bin/bash
# In the saleor env: uv from PyPI and Python 3.12 from uv (the env's pypi and github-releases
# presets), standing in for the toolchain install that waits for a yes on a terminal.
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq python3-venv >/dev/null 2>&1
python3 -m venv ~/.uvenv && ~/.uvenv/bin/pip install -q uv
mkdir -p ~/.local/bin && ln -sf ~/.uvenv/bin/uv ~/.local/bin/uv
uv python install 3.12 2>&1 | tail -1

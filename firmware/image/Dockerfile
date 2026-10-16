FROM ubuntu:24.04@sha256:534baea6a22c03a63003dbc8dbe78fe34bc0d7e595d9a9dc9834884ff530eb55
RUN apt-get update && apt-get install -y --no-install-recommends python3 python3-venv squashfs-tools ca-certificates && rm -rf /var/lib/apt/lists/*
COPY installer/requirements.txt /tmp/requirements.txt
RUN python3 -m venv /venv && /venv/bin/pip install --no-cache-dir --require-hashes -r /tmp/requirements.txt
ENV PATH="/venv/bin:$PATH"
ENTRYPOINT ["python3", "/source/firmware/image/recipe.py"]

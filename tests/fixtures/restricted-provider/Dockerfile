FROM python:3.12-slim-bookworm@sha256:632b142d1919e68b62ff253ce73cec78dc0ea7ae7809f096f50e36311ac3d0b2
COPY provider.py /opt/provider.py
ARG VERSION=1
ENV TEST_VERSION=$VERSION
USER 65532:65532
ENTRYPOINT ["python3", "-I", "-B", "/opt/provider.py"]

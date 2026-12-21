# syntax=docker/dockerfile:1
ARG LINK_BASE=link-lab-base:local
FROM ${LINK_BASE}
USER 0
RUN apt-get update && apt-get install -y --no-install-recommends python3 && rm -rf /var/lib/apt/lists/*
COPY controller.py /opt/mlink-lab.py
ARG COLOR=blue
ENV LINK_LAB_COLOR=${COLOR}
USER 10001:10001
EXPOSE 8080
ENTRYPOINT ["python3", "-B", "-I", "/opt/mlink-lab.py"]
CMD []

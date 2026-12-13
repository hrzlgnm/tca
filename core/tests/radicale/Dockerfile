# Hermetic Radicale for core integration tests. Fixtures are baked in, so every
# `docker compose up -d --force-recreate radicale` starts from the same seed.
FROM python:3.13-slim
RUN pip install --no-cache-dir radicale==3.9.2 \
 && useradd --system --home-dir /var/lib/radicale radicale
COPY config users /etc/radicale/
COPY --chown=radicale seed/ /var/lib/radicale/collections/
USER radicale
EXPOSE 5232
CMD ["radicale", "--config", "/etc/radicale/config"]

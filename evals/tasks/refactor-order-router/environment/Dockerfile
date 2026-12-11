FROM bp-eval-base:local

WORKDIR /app
COPY app/ /app/

RUN git init -q \
    && git add -A \
    && git commit -q -m "Initial commit" \
    && git tag start

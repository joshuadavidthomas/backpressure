FROM bp-eval-base:local

WORKDIR /app
COPY app/ /app/

RUN git init -q \
    && git add -A \
    && git commit -q -m "Initial v1 rule engine skeleton" \
    && git tag bp-eval-baseline

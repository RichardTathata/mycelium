# Ten workers, four stages, and nobody who hands out the work

Two hundred articles go through four stages. Each of ten workers can do all four. A worker looks where most work lies and takes from there. If one stage is slow, the workers gather at it, and nobody tells them to.

You need Docker ([shared setup](../README.md#shared-setup)).

```bash
cd examples/fluid_pipeline
docker compose up --build --scale worker=10
```

Watch the lines with `pressure:`. They show how much lies at each stage, and how much is being worked on. Make the third stage slow, and watch the work and the workers move there:

```bash
STAGE_C_SLEEP=1.0 docker compose up --build --scale worker=10
```

While it runs, add workers in another terminal. They begin at once, and nothing has to be told of them:

```bash
docker compose up --scale worker=15 --no-recreate
```

## The same with somebody in the middle

```bash
PIPELINE_MODE=push STAGE_C_SLEEP=1.0 docker compose up --build --scale worker=10
```

Now one program looks for free workers and sends each item to one of them. It works. Compare the time, the repeated tries and the length of its log with the run before. Stages, workers and articles are the same. Only who decides is another.

| | Workers take | One program sends |
|---|---|---|
| who decides | each worker, when it is free | the program, by what it last knew of the workers |
| where work waits | in a queue on one node | in the shared state of all nodes |
| a worker dies | its item comes back after a time | the program must notice, and send again |
| what must not fail | the queue's node, and a copy can take over | the program in the middle |

## What is where

| | |
|---|---|
| [`worker/worker.py`](worker/worker.py) | the worker. **Begin here** |
| [`worker/stages/`](worker/stages/) | the four stages: read, enrich, score, store |
| [`coordinator/coordinator.py`](coordinator/coordinator.py) | puts the articles in and counts them at the end. With `PIPELINE_MODE=push` it also hands out the work |
| [`ci_smoke.sh`](ci_smoke.sh) | both ways with 24 articles and without Docker. CI runs it |
| [`flow_networks.html`](flow_networks.html) | an essay on why the one grew out of the other |

To add a stage, write a function in `worker/stages/` and one line in `worker.py`. Not every worker has to know every stage. To use a real model, put the call where `score.py` now waits.

[Share out work](../../docs/develop/coordinating-work.md#a-queue-with-stages) explains the queue.

import Foundation
import LlamaEngine
import RewriterKit
import os

// cloak-rewriter-llama --name <model> --dir <model directory>
//
// The rewriter, on llama.cpp (decision 8 in docs/plan.md). It checks that the
// directory holds exactly the pinned files, loads the pinned GGUF file with
// llama.cpp and the pinned chat template, checks the pinned grammar, if the
// model rewords, against the one built in, signals ready, then answers one
// request at a time (a rewrite or a draft's details for a model that
// rewords, a Local Llama chat's next answer for one that answers) until the
// supervisor closes standard input or breaks the protocol. It then stops the
// request in progress, as a cancel does, and exits once that request's
// answer is written: with status 0 at the end of the channel, 2
// after a protocol fault. It exits with status 3, before it is ready, when
// the directory does not hold exactly the pinned files, and with 2 when
// anything else stops it loading.
// Signed with llama-worker/cloak-rewriter.entitlements, it runs in the App
// Sandbox with no network and reads files only under
// ~/Library/Application Support/Regents Cloak/models/.

let opts = WorkerBootstrap.initialize(
    usage: "usage: cloak-rewriter-llama --name <model> --dir <model directory> [--lora <adapter path>]",
    allowLora: true
)
let worker: Worker
do {
    worker = Worker(pin: opts.pin, engine: try Engine(pin: opts.pin, directory: opts.directory, lora: opts.lora))
} catch {
    stop("cannot load \(opts.name): \(error)")
}
log.info(
    "loaded \(opts.name, privacy: .public); weights \(worker.engine.weightsBytes) bytes, vision \(worker.engine.supportsVision), Metal allocated \(Engine.metalAllocatedBytes) bytes"
)
await WorkerBootstrap.runLoop(
    receive: { try worker.receive($0) },
    finish: {
        await worker.finish()
        worker.engine.close()
    }
)

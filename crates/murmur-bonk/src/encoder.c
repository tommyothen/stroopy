// Runs the audio half of Cohere Transcribe 2 Nano and keeps what its last layer
// says. llama.cpp only hands out a later step, so this watches for the right one.

#include <ggml-backend.h>
#include <llama.h>
#include <mtmd.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct encoder {
    mtmd_context *context;
    float *states;
    size_t length;
};

static bool watch(struct ggml_tensor *tensor, bool ask, void *data) {
    if (strcmp(tensor->name, "encoder_out") != 0) return !ask;
    if (ask) return true;
    struct encoder *encoder = data;
    size_t bytes = ggml_nbytes(tensor);
    float *states = realloc(encoder->states, encoder->length * sizeof(float) + bytes);
    if (!states) return false;
    encoder->states = states;
    ggml_backend_tensor_get(tensor, states + encoder->length, 0, bytes);
    encoder->length += bytes / sizeof(float);
    return true;
}

static void only_errors(enum ggml_log_level level, const char *text, void *data) {
    (void) data;
    if (level == GGML_LOG_LEVEL_ERROR) fputs(text, stderr);
}

struct encoder *encoder_open(const char *mmproj, const char *model_path) {
    llama_log_set(only_errors, NULL);
    mtmd_log_set(only_errors, NULL);
    ggml_backend_load_all();
    llama_backend_init();
    // Only its vocabulary is needed, to check that the two files belong together.
    struct llama_model_params model_params = llama_model_default_params();
    model_params.vocab_only = true;
    struct llama_model *model = llama_model_load_from_file(model_path, model_params);
    struct encoder *encoder = calloc(1, sizeof *encoder);
    if (!model || !encoder) return NULL;
    struct mtmd_context_params params = mtmd_context_params_default();
    params.cb_eval = watch;
    params.cb_eval_user_data = encoder;
    params.warmup = false;
    params.print_timings = false;
    encoder->context = mtmd_init_from_file(mmproj, model, params);
    return encoder->context ? encoder : NULL;
}

// Points `out` at the states, which last until the next call. Returns how many
// floats there are, or -1.
long encoder_run(struct encoder *encoder, const float *samples, size_t count, const float **out) {
    encoder->length = 0;
    mtmd_bitmap *audio = mtmd_bitmap_init_from_audio(count, samples);
    mtmd_input_chunks *chunks = mtmd_input_chunks_init();
    struct mtmd_input_text text = {0};
    text.text = mtmd_default_marker();
    text.text_len = strlen(text.text);
    text.parse_special = true;
    const mtmd_bitmap *audios[1] = {audio};
    int failed = mtmd_tokenize(encoder->context, chunks, &text, audios, 1);
    for (size_t i = 0; !failed && i < mtmd_input_chunks_size(chunks); i++) {
        const mtmd_input_chunk *chunk = mtmd_input_chunks_get(chunks, i);
        if (mtmd_input_chunk_get_type(chunk) == MTMD_INPUT_CHUNK_TYPE_AUDIO) {
            failed = mtmd_encode_chunk(encoder->context, chunk);
        }
    }
    mtmd_input_chunks_free(chunks);
    mtmd_bitmap_free(audio);
    *out = encoder->states;
    return failed ? -1 : (long) encoder->length;
}

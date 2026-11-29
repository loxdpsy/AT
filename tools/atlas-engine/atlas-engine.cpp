// atlas-engine: the offline translation engine of Atlas Translation, built from bergamot-translator (see CMakeLists.txt).
//
// It translates one language pair per process. The helper starts it with the folder of the pair (the files of one
// language pack, as downloaded and checked by the helper):
//
//   atlas-engine <pair folder>
//
// The engine loads the model files of the folder as they are (the files are not compressed), then prints the line
// "ready". After that it reads one line per text and writes one line back. Each line is the text in base64, so a
// text can hold any character, including new lines. The reply to an empty line is an empty line.
//
// The protocol has its own file handle. Anything the libraries print to stdout goes to stderr, so it cannot corrupt
// the replies.
#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <exception>
#include <filesystem>
#include <fstream>
#include <future>
#include <iostream>
#include <stdexcept>
#include <string>
#include <vector>

#include "common/file_stream.h"
#include "translator/parser.h"
#include "translator/response.h"
#include "translator/response_options.h"
#include "translator/service.h"

#include "pack_config.h"

#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#define DUP _dup
#define DUP2 _dup2
#define FILENO _fileno
#define FDOPEN _fdopen
#else
#include <unistd.h>
#define DUP dup
#define DUP2 dup2
#define FILENO fileno
#define FDOPEN fdopen
#endif


static const char kAlphabet[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

static std::string base64Encode(const std::string &in) {
  std::string out;
  out.reserve((in.size() + 2) / 3 * 4);
  size_t i = 0;
  for (; i + 2 < in.size(); i += 3) {
    unsigned v = (static_cast<unsigned char>(in[i]) << 16) | (static_cast<unsigned char>(in[i + 1]) << 8) |
                 static_cast<unsigned char>(in[i + 2]);
    out += kAlphabet[(v >> 18) & 63];
    out += kAlphabet[(v >> 12) & 63];
    out += kAlphabet[(v >> 6) & 63];
    out += kAlphabet[v & 63];
  }
  if (i + 1 == in.size()) {
    unsigned v = static_cast<unsigned char>(in[i]) << 16;
    out += kAlphabet[(v >> 18) & 63];
    out += kAlphabet[(v >> 12) & 63];
    out += "==";
  } else if (i + 2 == in.size()) {
    unsigned v = (static_cast<unsigned char>(in[i]) << 16) | (static_cast<unsigned char>(in[i + 1]) << 8);
    out += kAlphabet[(v >> 18) & 63];
    out += kAlphabet[(v >> 12) & 63];
    out += kAlphabet[(v >> 6) & 63];
    out += '=';
  }
  return out;
}

// Returns false when the input is not valid base64.
static bool base64Decode(const std::string &in, std::string &out) {
  out.clear();
  unsigned buffer = 0;
  int bits = 0;
  for (char c : in) {
    if (c == '\r' || c == '\n' || c == ' ') continue;
    if (c == '=') break;
    const char *p = nullptr;
    for (const char *a = kAlphabet; *a; ++a) {
      if (*a == c) {
        p = a;
        break;
      }
    }
    if (!p) return false;
    buffer = (buffer << 6) | static_cast<unsigned>(p - kAlphabet);
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out += static_cast<char>((buffer >> bits) & 0xFF);
    }
  }
  return true;
}

#ifdef _WIN32
static void setBinaryStdin() { _setmode(_fileno(stdin), _O_BINARY); }
#else
static void setBinaryStdin() {}
#endif

int main(int argc, char **argv) {
  if (argc != 2) {
    std::fprintf(stderr, "Usage: atlas-engine <language pack folder>\n");
    return 2;
  }

  // The protocol goes to a copy of stdout. Everything else written to stdout goes to stderr.
  const int protocolFd = DUP(FILENO(stdout));
  DUP2(FILENO(stderr), FILENO(stdout));
  FILE *protocol = FDOPEN(protocolFd, "w");
  if (!protocol) return 1;
  setBinaryStdin();

  using namespace marian::bergamot;
  try {
    AsyncService::Config serviceConfig;
    serviceConfig.numWorkers = 1;
    serviceConfig.cacheSize = 0;
    // Bergamot's default log level is "off", and it applies to Marian's loggers too. At "off", a fatal error (an
    // ABORT in Marian) aborts with no message. "warn" prints warnings and fatal errors to stderr.
    serviceConfig.logger.level = "warn";
    AsyncService service(serviceConfig);
    // Not validated, as Firefox's TranslationModel constructor does it. The validator aborts on configs that Firefox
    // accepts, and an abort prints nothing when quiet is on.
    auto options = parseOptionsFromString(modelConfig(fs::path(argv[1])), /*validate=*/false);
    // DIAGNOSTIC (remove when the Windows ARM64 trap is fixed): the model list as Marian reads it, to ATLAS_CONFIG_DUMP.
    if (const char *dump = std::getenv("ATLAS_CONFIG_DUMP")) {
      if (FILE *f = std::fopen(dump, "w")) {
        const std::string config = modelConfig(fs::path(argv[1]));
        std::fprintf(f, "config:\n%s\n", config.c_str());
        auto models = options->get<std::vector<std::string>>("models");
        std::fprintf(f, "models %zu\n", models.size());
        for (const auto &m : models) {
          std::fprintf(f, "size %zu cap %zu data %p first %.40s\n", m.size(), m.capacity(), static_cast<const void *>(m.data()), m.c_str());
        }
        std::fclose(f);
      }
    }
    std::shared_ptr<TranslationModel> model = service.createCompatibleModel(options);

    std::fprintf(protocol, "ready\n");
    std::fflush(protocol);

    ResponseOptions responseOptions;
    std::string line;
    while (std::getline(std::cin, line)) {
      if (!line.empty() && line.back() == '\r') line.pop_back();
      std::string text;
      if (!base64Decode(line, text)) {
        std::fprintf(protocol, "\n");
        std::fflush(protocol);
        continue;
      }
      std::string translated;
      if (!text.empty()) {
        std::promise<Response> promise;
        std::future<Response> future = promise.get_future();
        service.translate(model, std::move(text), [&promise](Response &&response) { promise.set_value(std::move(response)); },
                          responseOptions);
        translated = future.get().target.text;
      }
      const std::string reply = base64Encode(translated);
      std::fprintf(protocol, "%s\n", reply.c_str());
      std::fflush(protocol);
    }
  } catch (const std::exception &e) {
    std::fprintf(stderr, "atlas-engine: %s\n", e.what());
    return 1;
  }
  return 0;
}

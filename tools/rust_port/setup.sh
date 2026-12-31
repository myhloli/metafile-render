#!/bin/sh
# 冻结相同版本图元库及 Office 调用方，所有导入和语料写入均限定在 output 内。
set -eu
cd "$(dirname "$0")/../.."
mf="$PWD/review-artifacts/rust-port"
ref="$mf/source"
oracle="${1:?请传入含 source/demo 和 venv 的只读旧版验收环境路径}"
py="$oracle/venv/bin/python"
tag=6d1f5172897068212e3c25521a84416f76ed5a75
test "$(git rev-parse 'v0.4.2^{commit}')" = "$tag"
mkdir -p "$ref" "$mf/doc/src"
git archive "$tag" | tar -xf - -C "$ref"
cp "$oracle"/venv/lib/python*/site-packages/metafile_render/_metafile_points.abi3.so "$ref/src/metafile_render/"
cp -R "$oracle"/venv/lib/python*/site-packages/docvortex "$mf/doc/src/"
"$py" -IB "$ref/tools/fetch_corpus_sources.py" "$ref/tests/corpus/upstream-metafiles.json" "$mf/upstream"
"$py" -IB "$ref/tools/collect_metafile_corpus.py" --upstream "$mf/upstream/sources.json" --office-root "$oracle/source/demo" --docvortex-source "$mf/doc" --template-icons --controls "$ref/tests/fixtures/gdiplus" --output "$mf/corpus"

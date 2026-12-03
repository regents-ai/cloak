"""Qualify frozen public originals and questions. Every CPU inference has a fresh network-denied process."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import textwrap
import time

here = Path(__file__).resolve().parent
work = Path(sys.argv[2]).resolve()
work.mkdir(parents=True, exist_ok=True)
media = work / 'sources'
media.mkdir(exist_ok=True)
manifest = json.loads((here / 'manifest.json').read_text())
prereg = json.loads((here / 'preregister.json').read_text())
questions = sorted((label, query) for group in prereg.values() for label, query in group.items() if query)


def save(path, data):
    pending = path.with_suffix('.tmp')
    pending.write_text(json.dumps(data, indent=2))
    pending.replace(path)


def fetch(source):
    path = media / source['name']
    subprocess.run(['curl', '-fLsS', '--retry', '3', source['url'], '-o', str(path)], check=True)
    if hashlib.sha256(path.read_bytes()).hexdigest() != source['sha256']:
        raise ValueError('Published fixture changed: ' + source['name'])


if sys.argv[1] == 'fetch':
    with ThreadPoolExecutor(4) as pool:
        list(pool.map(fetch, manifest))
    for name in ['preregister.json', 'manifest.json']:
        shutil.copy(here / name, work / name)
    sys.exit(0)

pack = Path(sys.argv[3]).resolve()
binary = pack / 'node_modules/bare-runtime-darwin-arm64/bin/bare'
host = here.parents[1] / 'app/Sources/CloakChat/LocalMediaSearch.swift'
profile = textwrap.dedent(host.read_text().split('public static let sandbox = """')[1].split('"""')[0]).strip()
report = {'questions': [], 'sources': [], 'rows': [], 'errors': []}
vectors = {}
for kind, name, request in ([('questions', group, {'query': query}) for group, query in questions] +
                            [('sources', source['name'], {}) for source in manifest]):
    start = time.monotonic()
    try:
        with tempfile.TemporaryDirectory(prefix='cloak-corpus-') as directory:
            scratch = Path(directory).resolve()
            if kind == 'sources':
                shutil.copy(media / name, scratch / '0')
            shutil.copy(here / 'embed-one.cjs', scratch / 'embed-one.cjs')
            (scratch / 'input.json').write_text(json.dumps(request))
            cmd = ['/usr/bin/sandbox-exec', '-D', 'BARE='+str(binary), '-D', 'PACK='+str(pack), '-D',
                   'SCRATCH='+str(scratch), '-p', profile, str(binary), str(scratch/'embed-one.cjs'), str(pack), str(scratch)]
            subprocess.run(cmd, check=True, timeout=150, cwd=scratch, env={'HOME': str(scratch), 'TMPDIR':str(scratch), 'PATH':'/usr/bin:/bin'})
            vector = json.loads((scratch / 'embedding.json').read_text())
            if len(vector) != 768 or not all(math.isfinite(x) for x in vector):
                raise ValueError('Incomplete embedding')
            vectors[kind, name] = vector
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        report['errors'].append({'kind':kind, 'id':name, 'error':str(error)[:500]})
    elapsed = time.monotonic() - start
    report[kind].append({'id':name,'seconds':elapsed})
    print(kind, name, round(elapsed, 2), flush=True)
    save(work/'qvac-public.json',report)


def cosine(a,b):
    return sum(i*j for i,j in zip(a,b)) / math.sqrt(sum(i*i for i in a) * sum(j*j for j in b))


for group, query in questions:
    q = vectors.get(('questions', group))
    ranked = sorted([{'file':s['name'], 'score':cosine(q,vectors['sources',s['name']])} for s in manifest
                     if q is not None and ('sources',s['name']) in vectors], key=lambda x:-x['score'])
    expected = {s['name'] for s in manifest if s['category'] == group}
    rank = next((i for i,hit in enumerate(ranked,1) if hit['file'] in expected),None)
    report['rows'].append({'group':group,'query':query,'rank':rank,'ranking':ranked})
save(work/'qvac-public.json',report)
if report['errors']:
    sys.exit('One or more frozen inputs failed; consult the per-input results.')

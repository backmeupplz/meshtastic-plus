#!/usr/bin/env python3
"""Refreshes desktop/i18n/<language>.json from the phone apps' translations, so the same words mean the same things.

Every tr("…")/trf("…") text in desktop/src (and the region names) gets the iPhone app's translation of the same English
(ios/MeshPlus/Localizable.xcstrings, `{}` for `%@`), else the Android app's (app/src/main/res/values-*/strings.xml),
else the one already in the file, written by hand. Prints what still needs a hand translation; `cargo test` fails until
every language has it.  Run: python3 desktop/i18n/sync.py
"""
import json, os, re, xml.etree.ElementTree as ET

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
I18N = f'{ROOT}/desktop/i18n'
ANDROID = {'de': 'de', 'en-GB': 'en-rGB', 'es': 'es', 'es-419': 'b+es+419', 'fr': 'fr', 'hi': 'hi', 'id': 'in', 'it': 'it',
           'ja': 'ja', 'ko': 'ko', 'nl': 'nl', 'pl': 'pl', 'pt-BR': 'pt-rBR', 'pt-PT': 'pt-rPT', 'ru': 'ru', 'sv': 'sv', 'th': 'th',
           'tr': 'tr', 'uk': 'uk', 'vi': 'vi', 'zh-Hans': 'b+zh+Hans', 'zh-Hant': 'b+zh+Hant'}
# Where the phone apps' wording doesn't fit the desktop: their "Direct" (0 hops) reads as "direct message" in these
KEEP = {'Direct': ['th', 'vi', 'zh-Hans', 'zh-Hant', 'ja', 'ko'],
        'Blocked': ['ru']}  # the blocked nodes' list heading, not one node's state

texts = []
for f in ['main.rs', 'mesh.rs', 'links.rs', 'settings.rs', 'map.rs', 'mqtt.rs']:  # the files i18n.rs's test reads
    src = open(f'{ROOT}/desktop/src/{f}').read()
    texts += [m.replace('\\"', '"').replace('\\n', '\n') for m in re.findall(r'(?<![\w])trf?\("((?:[^"\\]|\\.)*)"', src)]
    if f.endswith('mesh.rs'):
        regions = src[src.index('pub const REGIONS'):]
        texts += re.findall(r'\(\d+, "([^"]+)"\)', regions[:regions.index('];')])
texts += ['Out of reach, reconnecting…', 'Not set', 'USB', 'Wi-Fi', 'Bluetooth']  # reach tr() through a variable
texts = list(dict.fromkeys(texts))

ios = json.load(open(f'{ROOT}/ios/MeshPlus/Localizable.xcstrings'))['strings']
def from_ios(v):
    v = re.sub(r'%(\d)\$(@|lld)', r'{\1}', v)
    return v.replace('%@', '{}').replace('%lld', '{}').replace('%.1f', '{}').replace('%%', '%')
def android(dir):
    p = f'{ROOT}/app/src/main/res/{dir}/strings.xml'
    if not os.path.exists(p): return {}
    # %1$s -> {1}, %s -> {}
    fix = lambda v: re.sub(r'%(\d)\$[sd]', r'{\1}', v.replace("\\'", "'").replace('\\"', '"').replace('\\n', '\n')).replace('%s', '{}').replace('%d', '{}')
    return {e.get('name'): fix(e.text) for e in ET.parse(p).getroot() if e.tag == 'string' and e.text}
android_en = {re.sub(r'\{\d\}', '{}', v): k for k, v in reversed(list(android('values').items()))}

missing = {}
for lang, dir in ANDROID.items():
    path = f'{I18N}/{lang}.json'
    old = json.load(open(path)) if os.path.exists(path) else {}
    strings = android(f'values-{dir}')
    out = {}
    for t in texts:
        key = next((k for k in (t, t.replace('%', '%%').replace('{}', '%@'), t.replace('{}', '%.1f')) if k in ios), None)
        unit = ios[key].get('localizations', {}).get(lang, {}).get('stringUnit') if key else None
        v = from_ios(unit['value']) if unit else strings.get(android_en.get(t))
        if t in old and (v is None or lang in KEEP.get(t, [])): v = old[t]
        if v is None and lang != 'en-GB': missing.setdefault(t, []).append(lang)
        if v is not None and (lang != 'en-GB' or v != t): out[t] = v  # en-GB: only where British English differs
    with open(path, 'w') as f:
        json.dump(out, f, ensure_ascii=False, indent=1, sort_keys=True)
        f.write('\n')
for t, langs in missing.items(): print(f'needs a translation: {t!r} in {", ".join(langs)}')

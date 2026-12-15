"""Exercise patch behavior with compatibility shims for the host's old HA/Python."""
import asyncio
import importlib
import json
from pathlib import Path
import sys
import types
from contextlib import asynccontextmanager

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
PATCH = ROOT / "ha-patch/custom_components/ralo"


@pytest.fixture
def module(monkeypatch):
    import homeassistant.exceptions as exceptions
    if not hasattr(exceptions, "ServiceValidationError"):
        class ServiceValidationError(Exception):
            def __init__(self, **kwargs):
                super().__init__(kwargs.get("translation_key"))
        monkeypatch.setattr(exceptions, "ServiceValidationError", ServiceValidationError, raising=False)
    if not hasattr(asyncio, "timeout"):
        import async_timeout
        monkeypatch.setattr(asyncio, "timeout", async_timeout.timeout, raising=False)
    package = types.ModuleType("_ralo_timeline_patch")
    package.__path__ = [str(PATCH)]
    monkeypatch.setitem(sys.modules, package.__name__, package)
    const = types.ModuleType(package.__name__ + ".const")
    const.DOMAIN = "ralo"
    monkeypatch.setitem(sys.modules, const.__name__, const)
    for name in ("api", "timeline_services"):
        monkeypatch.delitem(sys.modules, package.__name__ + "." + name, raising=False)
    return importlib.import_module(package.__name__ + ".timeline_services")


def run(coroutine):
    return asyncio.run(coroutine)


class FakeHass:
    def __init__(self, api=None):
        self.registered = {}
        self.services = types.SimpleNamespace(async_register=self.register)
        self.data = {"ralo": {"entry-one": types.SimpleNamespace(api=api)}}
        self.config = types.SimpleNamespace(is_allowed_path=lambda p: False)

    def register(self, domain, name, handler, **kwargs):
        self.registered[name] = (handler, kwargs)

    async def async_add_executor_job(self, func):
        return func()


def test_registration_account_default_privacy_and_response(module):
    class Api:
        account = "111"
        async def timeline_post_options(self):
            return {"typo_presets": [{"id": "observed"}]}
        async def timeline_post(self, body, image):
            assert body == {"text": "hello", "privacy": "only_me"}
            assert image is None
            return {"feed_id": "9007199254740993", "ok": True}
    hass = FakeHass(Api())
    module.async_register_timeline_services(hass, lambda *_: (None, hass.data['ralo']['entry-one'].api))
    handler, meta = hass.registered['timeline_post']
    call = types.SimpleNamespace(data=meta['schema']({'account': '111', 'message': 'hello'}))
    assert run(handler(call))['fid'] == "9007199254740993"
    get, meta = hass.registered['timeline_post_options']
    assert meta['supports_response'] == module.SupportsResponse.ONLY
    assert run(get(types.SimpleNamespace(data={'account': 'entry-one'})))['typo_presets'][0]['id'] == 'observed'
    with pytest.raises(module.ServiceValidationError):
        run(get(types.SimpleNamespace(data={'account': 'missing'})))


def test_local_path_allowlist_and_size(module, tmp_path):
    path = tmp_path / 'image.jpg'
    path.write_bytes(b'image')
    hass = FakeHass()
    with pytest.raises(module.ServiceValidationError):
        run(module._image(hass, {'image_path': str(path)}))
    hass.config.is_allowed_path = lambda p: p == str(path.resolve())
    assert run(module._image(hass, {'image_path': str(path)})) == b'image'
    path.write_bytes(b'x' * (module.MAX_IMAGE + 1))
    with pytest.raises(module.ServiceValidationError):
        run(module._image(hass, {'image_path': str(path)}))


def test_conflicting_sources_and_invalid_url(module):
    with pytest.raises(module.ServiceValidationError):
        run(module._image(FakeHass(), {'image_path':'x', 'image_url':'https://example.invalid/x'}))
    with pytest.raises(module.ServiceValidationError):
        run(module._image(FakeHass(), {'image_url':'file:///etc/passwd'}))


def test_http_reads_all_chunks_and_enforces_cap(module, monkeypatch):
    chunks = [b'a', b'bc']
    class Content:
        async def iter_chunked(self, size):
            for chunk in chunks:
                yield chunk
    response = types.SimpleNamespace(content_length=None, content=Content(), raise_for_status=lambda: None)
    class Session:
        @asynccontextmanager
        async def get(self, url, **kwargs):
            assert kwargs['timeout'].total == 30
            yield response
    monkeypatch.setattr(module, 'async_get_clientsession', lambda _: Session())
    assert run(module._download(None, 'https://example.invalid/image')) == b'abc'
    monkeypatch.setattr(module, 'MAX_IMAGE', 2)
    with pytest.raises(module.ServiceValidationError):
        run(module._download(None, 'http://example.invalid/image'))


def test_camera_and_media_source(module, monkeypatch):
    camera = types.ModuleType('homeassistant.components.camera')
    async def snapshot(hass, source, timeout):
        assert source == 'camera.front' and timeout == 30
        return types.SimpleNamespace(content=b'snapshot')
    camera.async_get_image = snapshot
    monkeypatch.setitem(sys.modules, camera.__name__, camera)
    assert run(module._image(FakeHass(), {'image_entity':'camera.front'})) == b'snapshot'
    media = types.ModuleType('homeassistant.components.media_source')
    async def resolve(hass, source, _):
        assert source == 'media-source://image'
        return types.SimpleNamespace(url='/media/image')
    media.async_resolve_media = resolve
    player = types.ModuleType('homeassistant.components.media_player')
    player.async_process_play_media_url = lambda hass, url: 'https://ha.invalid' + url
    import homeassistant.components as components
    monkeypatch.setattr(components, 'media_source', media, raising=False)
    monkeypatch.setitem(sys.modules, media.__name__, media)
    monkeypatch.setitem(sys.modules, player.__name__, player)
    async def download(hass, url):
        assert url == 'https://ha.invalid/media/image'
        return b'media-image'
    monkeypatch.setattr(module, '_download', download)
    assert run(module._image(FakeHass(), {'media_content_id':'media-source://image'})) == b'media-image'


def test_post_image_options_and_error_mapping(module, monkeypatch):
    class Api:
        account = '111'
        async def timeline_post(self, body, image):
            assert image == b'image' and body['type'] == 'photo'
            raise module.ZaloCallError('upstream rejected')
    hass = FakeHass(Api())
    module.async_register_timeline_services(hass, lambda *_: (None, hass.data['ralo']['entry-one'].api))
    async def image(*_):
        return b'image'
    monkeypatch.setattr(module, '_image', image)
    handler, meta = hass.registered['timeline_post']
    with pytest.raises(module.HomeAssistantError, match='upstream rejected'):
        run(handler(types.SimpleNamespace(data=meta['schema']({'message':'x'}))))
    with pytest.raises(module.ServiceValidationError):
        run(handler(types.SimpleNamespace(data=meta['schema']({'typo_preset':'x'}))))


def test_api_multipart_no_retry_and_unicode_json(module, monkeypatch):
    api_mod = importlib.import_module('_ralo_timeline_patch.api')
    api = api_mod.ZaloCallApi(None, 'http://ralo.invalid', 'u', 'p', account='111')
    calls = []
    async def request(*args, **kwargs):
        calls.append((args, kwargs))
        return {'feed_id':'7'}
    monkeypatch.setattr(api, '_request', request)
    assert run(api.timeline_post({'text':'Chào', 'tags':[123]}, b'image'))['feed_id'] == '7'
    assert calls[0][1]['retry'] is False
    assert calls[0][1]['timeout'].total == 60
    form = calls[0][1]['data']
    assert form.is_multipart
    assert [field[2] for field in form._fields][:2] == ['Chào', '[123]']

    assert run(api.timeline_post({'text': 'Album', 'type': 'album'}, files=[
        ('file_0', b'p0', 'photo_0.jpg', 'application/octet-stream'),
        ('file_1', b'p1', 'photo_1.jpg', 'application/octet-stream'),
    ]))['feed_id'] == '7'
    assert calls[1][1]['retry'] is False
    assert calls[1][1]['timeout'].total == 180
    album_fields = calls[1][1]['data']._fields
    assert [(f[0]['name'], f[2]) for f in album_fields[2:]] == [('file_0', b'p0'), ('file_1', b'p1')]

    assert run(api.timeline_post({'text': 'Vid', 'type': 'video'}, files=[
        ('video', b'mp4', 'timeline-video.mp4', 'video/mp4'),
    ]))['feed_id'] == '7'
    assert calls[2][1]['retry'] is False
    assert calls[2][1]['timeout'].total == 180
    assert calls[2][1]['data']._fields[2][0]['name'] == 'video'

    assert run(api.timeline_post({'text': 'Plain'}))['feed_id'] == '7'
    assert calls[3][1]['retry'] is False
    assert calls[3][1]['json'] == {'text': 'Plain'}


def test_album_paths_urls_and_validation(module, tmp_path, monkeypatch):
    p1 = tmp_path / 'a.jpg'
    p2 = tmp_path / 'b.jpg'
    p1.write_bytes(b'img1')
    p2.write_bytes(b'img2')
    posted = []

    class Api:
        account = '111'
        async def timeline_post(self, body, image=None, *, files=None):
            posted.append((body, image, files))
            return {'feed_id': '42'}

    hass = FakeHass(Api())
    hass.config.is_allowed_path = lambda p: p in {str(p1.resolve()), str(p2.resolve())}
    module.async_register_timeline_services(hass, lambda *_: (None, hass.data['ralo']['entry-one'].api))
    handler, meta = hass.registered['timeline_post']

    res = run(handler(types.SimpleNamespace(data=meta['schema']({
        'message': 'album',
        'image_paths': [str(p1), str(p2)],
    }))))
    assert res['fid'] == '42'
    assert posted[0][0]['type'] == 'album'
    assert posted[0][1] is None
    assert posted[0][2] == [
        ('file_0', b'img1', 'photo_0.jpg', 'application/octet-stream'),
        ('file_1', b'img2', 'photo_1.jpg', 'application/octet-stream'),
    ]

    async def fake_download(hass_arg, url):
        return f'bytes:{url}'.encode()
    monkeypatch.setattr(module, '_download', fake_download)
    run(handler(types.SimpleNamespace(data=meta['schema']({
        'image_urls': ['https://example.invalid/1.jpg', 'https://example.invalid/2.jpg'],
    }))))
    assert posted[1][0]['type'] == 'album'
    assert [f[0] for f in posted[1][2]] == ['file_0', 'file_1']

    for bad_count in ([str(p1)], [str(p1)] * 21):
        with pytest.raises(module.ServiceValidationError, match='timeline_album_count'):
            run(handler(types.SimpleNamespace(data=meta['schema']({'image_paths': bad_count}))))

    with pytest.raises(module.ServiceValidationError, match='timeline_media_conflict'):
        run(handler(types.SimpleNamespace(data=meta['schema']({
            'image_paths': [str(p1), str(p2)],
            'image_urls': ['https://example.invalid/1.jpg', 'https://example.invalid/2.jpg'],
        }))))


def test_video_path_url_media_source_and_limits(module, tmp_path, monkeypatch):
    vp = tmp_path / 'clip.mp4'
    vp.write_bytes(b'video-bytes')
    posted = []

    class Api:
        account = '111'
        async def timeline_post(self, body, image=None, *, files=None):
            posted.append((body, image, files))
            return {'feed_id': '99'}

    hass = FakeHass(Api())
    module.async_register_timeline_services(hass, lambda *_: (None, hass.data['ralo']['entry-one'].api))
    handler, meta = hass.registered['timeline_post']

    with pytest.raises(module.ServiceValidationError, match='timeline_video_path'):
        run(handler(types.SimpleNamespace(data=meta['schema']({'video_path': str(vp)}))))

    hass.config.is_allowed_path = lambda p: p == str(vp.resolve())
    assert run(handler(types.SimpleNamespace(data=meta['schema']({'video_path': str(vp)}))))['fid'] == '99'
    assert posted[0][0]['type'] == 'video'
    assert posted[0][2] == [('video', b'video-bytes', 'timeline-video.mp4', 'video/mp4')]

    class Content:
        async def iter_chunked(self, size):
            yield b'streamed-video'
    response = types.SimpleNamespace(content_length=None, content=Content(), raise_for_status=lambda: None)
    class Session:
        @asynccontextmanager
        async def get(self, url, **kwargs):
            assert kwargs['timeout'].total == 60
            yield response
    monkeypatch.setattr(module, 'async_get_clientsession', lambda _: Session())

    run(handler(types.SimpleNamespace(data=meta['schema']({'video_url': 'https://example.invalid/v.mp4'}))))
    assert posted[1][0]['type'] == 'video'
    assert posted[1][2] == [('video', b'streamed-video', 'timeline-video.mp4', 'video/mp4')]

    media = types.ModuleType('homeassistant.components.media_source')
    async def resolve(hass_arg, source, _):
        assert source == 'media-source://video/1'
        return types.SimpleNamespace(url='/media/v.mp4')
    media.async_resolve_media = resolve
    player = types.ModuleType('homeassistant.components.media_player')
    player.async_process_play_media_url = lambda hass_arg, url: 'https://ha.invalid' + url
    import homeassistant.components as components
    monkeypatch.setattr(components, 'media_source', media, raising=False)
    monkeypatch.setitem(sys.modules, media.__name__, media)
    monkeypatch.setitem(sys.modules, player.__name__, player)
    run(handler(types.SimpleNamespace(data=meta['schema']({'video_media_content_id': 'media-source://video/1'}))))
    assert posted[2][0]['type'] == 'video'

    monkeypatch.setattr(module, 'MAX_VIDEO', 5)
    with pytest.raises(module.ServiceValidationError, match='timeline_video_size'):
        run(handler(types.SimpleNamespace(data=meta['schema']({'video_url': 'https://example.invalid/v.mp4'}))))
    with pytest.raises(module.ServiceValidationError, match='timeline_video_url'):
        run(handler(types.SimpleNamespace(data=meta['schema']({'video_url': 'file:///tmp/v.mp4'}))))
    with pytest.raises(module.ServiceValidationError, match='timeline_media_conflict'):
        run(handler(types.SimpleNamespace(data=meta['schema']({
            'video_path': str(vp),
            'video_url': 'https://example.invalid/v.mp4',
        }))))


def test_sticker_link_song_and_media_conflicts(module, tmp_path):
    p1 = tmp_path / 'a.jpg'
    p2 = tmp_path / 'b.jpg'
    p1.write_bytes(b'img1')
    p2.write_bytes(b'img2')
    posted = []

    class Api:
        account = '111'
        async def timeline_post(self, body, image=None, *, files=None):
            posted.append((body, image, files))
            return {'feed_id': '123'}

    hass = FakeHass(Api())
    hass.config.is_allowed_path = lambda p: p in {str(p1.resolve()), str(p2.resolve())}
    module.async_register_timeline_services(hass, lambda *_: (None, hass.data['ralo']['entry-one'].api))
    handler, meta = hass.registered['timeline_post']

    run(handler(types.SimpleNamespace(data=meta['schema']({'sticker_id': 777}))))
    assert posted[0][0] == {'text': '', 'privacy': 'only_me', 'type': 'sticker', 'sticker_id': 777}
    assert posted[0][1] is None and posted[0][2] is None

    run(handler(types.SimpleNamespace(data=meta['schema']({'link_url': 'https://example.com/news', 'message': 'Read'}))))
    assert posted[1][0] == {'text': 'Read', 'privacy': 'only_me', 'type': 'link', 'link_url': 'https://example.com/news'}

    with pytest.raises(module.ServiceValidationError, match='timeline_link_url'):
        run(handler(types.SimpleNamespace(data=meta['schema']({'link_url': 'ftp://example.com/x'}))))

    # Song with single photo and album
    run(handler(types.SimpleNamespace(data=meta['schema']({'image_path': str(p1), 'song_id': 's-1'}))))
    assert posted[2][0]['type'] == 'photo'
    assert posted[2][0]['song'] == {'id': 's-1', 'enable_lyric': False}

    run(handler(types.SimpleNamespace(data=meta['schema']({
        'image_paths': [str(p1), str(p2)],
        'song_id': 's-2',
        'song_enable_lyric': True,
    }))))
    assert posted[3][0]['type'] == 'album'
    assert posted[3][0]['song'] == {'id': 's-2', 'enable_lyric': True}

    # Song rejected on non-photo/album posts and empty song_id
    for bad_song_payload in (
        {'message': 'text', 'song_id': 's-1'},
        {'sticker_id': 1, 'song_id': 's-1'},
        {'link_url': 'https://example.com', 'song_id': 's-1'},
    ):
        with pytest.raises(module.ServiceValidationError, match='timeline_song_requires_photo'):
            run(handler(types.SimpleNamespace(data=meta['schema'](bad_song_payload))))

    with pytest.raises(module.ServiceValidationError, match='timeline_song_id'):
        run(handler(types.SimpleNamespace(data=meta['schema']({'image_path': str(p1), 'song_id': '  '}))))

    # Media exclusivity conflicts
    for conflict in (
        {'image_path': str(p1), 'image_paths': [str(p1), str(p2)]},
        {'image_path': str(p1), 'sticker_id': 5},
        {'sticker_id': 5, 'link_url': 'https://example.com'},
        {'image_paths': [str(p1), str(p2)], 'link_url': 'https://example.com'},
    ):
        with pytest.raises(module.ServiceValidationError, match='timeline_media_conflict'):
            run(handler(types.SimpleNamespace(data=meta['schema'](conflict))))

    # Preset/checkin forbidden on all media types
    for media_payload in (
        {'image_paths': [str(p1), str(p2)], 'typo_preset': 'p1'},
        {'sticker_id': 5, 'checkin': True},
        {'link_url': 'https://example.com', 'typo_preset': 'p1'},
    ):
        with pytest.raises(module.ServiceValidationError, match='timeline_photo_options'):
            run(handler(types.SimpleNamespace(data=meta['schema'](media_payload))))


def test_timeline_translations_and_exceptions_complete():
    import re
    services = yaml.safe_load((PATCH / 'services.yaml').read_text())
    src = (PATCH / 'timeline_services.py').read_text()
    error_keys = set(re.findall(r'_invalid\("([^"]+)"\)', src))
    for lang in ('en', 'vi'):
        trans = json.loads((PATCH / f'translations/{lang}.json').read_text())
        for service in ('timeline_post', 'timeline_post_options'):
            assert set(trans['services'][service]['fields']) == set(services[service]['fields'])
        assert error_keys <= set(trans['exceptions'])


def test_yaml_translations_preserve_baseline_and_cover_fields():
    reference = ROOT / 'tham-khao/ha-ralo/ralo'
    if not reference.exists():
        pytest.skip('baseline reference directory not present')
    ttl_services = {
        'send_message', 'send_link', 'send_file',
        'send_image', 'send_image_to_user', 'send_images_to_user',
        'send_image_to_group', 'send_images_to_group',
        'send_voice', 'send_video', 'send_sticker', 'quote_message',
    }
    services = yaml.safe_load((PATCH/'services.yaml').read_text())
    baseline = yaml.safe_load((reference/'services.yaml').read_text())
    for k, v in baseline.items():
        cur = services[k]
        if k in ttl_services:
            cur = {**cur, 'fields': {fk: fv for fk, fv in cur['fields'].items() if fk != 'tu_xoa_sau'}}
        elif k == 'update_auto_delete_chat':
            ttl = dict(cur['fields']['ttl'])
            ttl['selector'] = {'select': {'options': [
                opt for opt in ttl['selector']['select']['options'] if opt.get('value') != '1209600000'
            ]}}
            ttl['name'] = v['fields']['ttl']['name']
            cur = {**cur, 'fields': {**cur['fields'], 'ttl': ttl}}
        assert cur == v, k
    for lang in ('en','vi'):
        current = json.loads((PATCH/f'translations/{lang}.json').read_text())
        old = json.loads((reference/f'translations/{lang}.json').read_text())
        assert all(current[k] == v for k, v in old.items() if k != 'services')
        assert all(current['services'][k] == v for k, v in old.get('services', {}).items())
        for service in ('timeline_post','timeline_post_options'):
            assert set(current['services'][service]['fields']) == set(services[service]['fields'])

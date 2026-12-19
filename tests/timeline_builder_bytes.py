"""Run the production builders with rustc only; serde/UI/network are outside this harness."""
import pathlib, re, subprocess, tempfile
root = pathlib.Path(__file__).resolve().parents[1]
s = (root / 'src/mobile/timeline.rs').read_text()
part = s[s.index('pub struct PostExtras {'):s.index('pub fn build_delete_post_params')]
part = re.sub(r'#\[serde[^\n]*\]\n', '', part)
part = re.sub(r'#\[derive\([^\n]*\)\]', '#[derive(Debug, Clone, Default)]', part)
part = '#[derive(Debug, Clone, Default)]\n' + part
info = s[s.index('pub struct TypofeedInfo {'):s.index('\n#[derive', s.index('pub struct TypofeedInfo {'))]
const = (root / 'src/mobile/constants.rs').read_text()
constants = '\n'.join(re.findall(r'(?:pub )?const (?:CLIENT_TYPE_IOS|CLIENT_VERSION_IOS)[^\n]*', const))
constants += '\n' + '\n'.join(re.findall(r'(?:pub )?const (?:MAX_POST_UTF8_BYTES|MAX_PRIVACY_IDS|PHOTO_POST_TRACKING_SOURCE|PHOTO_POST_TRACKING_PARAMS)[^\n]*', s))
tests = []
for name in ['vector_5_create_text_post_1233_4_exact_hex', 'vector_6_create_photo_post_1796_1_exact_hex', 'text_extras_wire_layout_and_typo', 'photo_extras_wire_layout_and_reject_invalid_options', 'typofeed_id_without_info_uses_sentinels']:
    start = s.index('    fn ' + name)
    end = s.index('\n    #[test]', start)
    tests.append('#[test]\n' + s[start:end])
stubs = '''#[derive(Debug)] pub enum MobileError { InvalidArgument(String) }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum PostPrivacy { Friends = 0, OnlyMe = 1, Some = 2, Except = 3 }
impl PostPrivacy {
    fn as_i16(self) -> i16 { self as i16 }
    fn requires_list(self) -> bool { matches!(self, Self::Some | Self::Except) }
}
fn hex_lower(b: &[u8]) -> String { b.iter().map(|v| format!("{v:02x}")).collect() }
'''
with tempfile.TemporaryDirectory(prefix='.timeline-bytes-', dir=root) as temp:
    p = pathlib.Path(temp)
    (p / 'bytes.rs').write_text(constants + stubs + info + part + '\n'.join(tests))
    subprocess.run(['rustc', '--edition=2024', '--test', str(p/'bytes.rs'), '-o', str(p/'bytes')], check=True)
    subprocess.run([str(p/'bytes')], check=True)

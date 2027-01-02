// 扩展名 -> 粗分类，供 FileIcon（手绘回落图标选形状）和 PreviewPane（代码类
// 文件正文用等宽字体）共用，避免两处各自维护一份扩展名集合走漂。

// 跟 Rust 侧 `ext_groups.rs` 的 LANGUAGES 保持一致（test:unit 会检查），另加 html / htm / ipynb。
const CODE_EXTS = new Set(
	[
		'rs',
		'c h cc cpp cxx hh hpp hxx inl',
		'cs csx',
		'vb vbs bas',
		'fs fsi fsx',
		'sln csproj vbproj fsproj props targets xaml resx cshtml razor',
		'm mm',
		'go',
		'java',
		'kt kts',
		'groovy gradle',
		'scala sbt',
		'swift',
		'dart',
		'zig',
		'nim',
		'py pyi pyw pyx pxd',
		'pl pm pod t xs',
		'rb erb rake gemspec',
		'php phtml',
		'lua',
		'tcl',
		'r rmd',
		'jl',
		'f90 f95 f03 f08 for',
		'pas dpr lpr',
		'sra srd srf srj srm srp srq srs sru srw srx pbt pbw pbg pbr',
		'adb ads',
		'cob cbl cpy',
		'hs lhs',
		'ml mli',
		'ex exs erl hrl',
		'clj cljs cljc edn',
		'lisp el scm rkt',
		'asm s',
		'v sv svh vhdl',
		'sol',
		'gd qml',
		'js mjs cjs jsx coffee',
		'ts mts cts tsx',
		'vue svelte astro',
		'css scss sass less styl',
		'hbs ejs pug twig j2 liquid mustache jsp asp aspx',
		'sh bash zsh fish ksh awk',
		'ps1 psm1 psd1',
		'bat cmd',
		'ahk au3',
		'vim',
		'sql',
		'glsl wgsl hlsl vert frag metal',
		'xml xsl xslt xsd json jsonc json5 yaml yml toml properties',
		'graphql gql proto thrift',
		'cmake mk bzl bazel dockerfile tf tfvars hcl nix',
		'gitignore dockerignore editorconfig diff patch',
		'html htm ipynb'
	].flatMap((exts) => exts.split(' '))
);
const CODE_FILENAMES = new Set([
	'dockerfile',
	'containerfile',
	'makefile',
	'gnumakefile',
	'justfile',
	'procfile',
	'rakefile',
	'gemfile',
	'vagrantfile',
	'jenkinsfile'
]);
const DOC_EXTS = new Set([
	'md',
	'markdown',
	'txt',
	'log',
	'csv',
	'tsv',
	'ini',
	'cfg',
	'conf',
	'rst',
	'adoc',
	'tex',
	'org',
	'docx',
	'xlsx',
	'pptx'
]);

// 跟 Rust 侧 dowse-core::ocr 的 IMAGE_EXTS 保持一致（png/jpg/jpeg/webp/bmp，
// 见 docs/DESIGN-M4-OCR管线.md 第三节"范围"）。前端没有单独的 command 去问
// "这是不是图片"，直接按扩展名分类，跟 kindOf 的其它分支同一套逻辑。
const IMAGE_EXTS = new Set(['png', 'jpg', 'jpeg', 'webp', 'bmp']);

export function extOf(path: string): string {
	const dot = path.lastIndexOf('.');
	const slash = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
	if (dot <= slash) return '';
	return path.slice(dot + 1).toLowerCase();
}

export type FileKind = 'pdf' | 'code' | 'doc' | 'image' | 'file';

export function kindOf(path: string): FileKind {
	const ext = extOf(path);
	if (ext === 'pdf') return 'pdf';
	if (IMAGE_EXTS.has(ext)) return 'image';
	if (CODE_EXTS.has(ext)) return 'code';
	if (DOC_EXTS.has(ext)) return 'doc';
	if (ext === '') {
		const slash = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
		const base = path.slice(slash + 1).toLowerCase();
		if (CODE_FILENAMES.has(base)) return 'code';
	}
	return 'file';
}

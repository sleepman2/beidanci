/** 明暗分组同时决定原生控件和插画的显示方式。 */
export type Scheme = 'light' | 'dark'

/** 主题文件的颜色键与编辑器的中文标签共用一份定义。 */
export const colorLabels = {
  canvas: '页面背景',
  paper: '卡片背景',
  soft: '选中背景',
  subtle: '悬停背景',
  line: '分隔线',
  ink: '正文',
  secondaryInk: '次要文字',
  muted: '辅助文字',
  accent: '强调色与答对提示',
  accentHover: '主按钮悬停',
  onAccent: '主按钮文字',
  error: '错误与答错提示',
  errorBg: '错误背景',
  reviewInk: '复习图标',
  reviewBg: '复习背景',
  chartLearn: '新学柱状图',
  chartReview: '复习柱状图',
  heroBg: '插画背景',
  heroOverlay: '插画遮罩',
  heroText: '插画说明文字',
}

/** 导入、编辑及渲染仅接受这里列出的颜色。 */
export type ColorKey = keyof typeof colorLabels
/** 继承完成后，页面和缩略图均使用完整配色。 */
export type Palette = Record<ColorKey, string>

/** 内置标识用于持久化和主题分享，改名时仍要保留。 */
interface Preset {
  /** 主题文件中可引用的固定标识。 */
  id: string
  /** 选择器展示的名称。 */
  name: string
  /** 所属的日间或夜间分组。 */
  scheme: Scheme
  /** 自定义主题继承的基础色。 */
  colors: Palette
}

/** 每组第一项为拾词的默认主题。 */
export const presets: Preset[] = [
  {
    id: 'shici-light', name: '拾词青', scheme: 'light',
    colors: {
      canvas: '#f8faf7', paper: '#ffffff', soft: '#e7f4ed', subtle: '#f2f6f2', line: '#dfe9e4',
      ink: '#173e37', secondaryInk: '#516b63', muted: '#60766f',
      accent: '#136d59', accentHover: '#0c5948', onAccent: '#ffffff',
      error: '#9b3639', errorBg: '#fff0ea', reviewInk: '#b56a34', reviewBg: '#fff1df',
      chartLearn: '#29967c', chartReview: '#edb476',
      heroBg: '#e1f3ea', heroOverlay: '#c9ead5', heroText: '#325e52',
    },
  },
  {
    id: 'paper', name: '宣纸', scheme: 'light',
    colors: {
      canvas: '#f6f0e5', paper: '#fffcf5', soft: '#f5e5ce', subtle: '#f8f1e5', line: '#e5d9c5',
      ink: '#413323', secondaryInk: '#65523e', muted: '#77634f',
      accent: '#96502a', accentHover: '#7d3c1b', onAccent: '#fffdf7',
      error: '#a13031', errorBg: '#fce5db', reviewInk: '#566c49', reviewBg: '#e7ecda',
      chartLearn: '#b06a3e', chartReview: '#879969',
      heroBg: '#f5e7c9', heroOverlay: '#e6b576', heroText: '#64442b',
    },
  },
  {
    id: 'sky', name: '晴空', scheme: 'light',
    colors: {
      canvas: '#f0f6fc', paper: '#ffffff', soft: '#deedff', subtle: '#edf4fb', line: '#d4e2ef',
      ink: '#1a354f', secondaryInk: '#405d79', muted: '#566d84',
      accent: '#2066ac', accentHover: '#15518f', onAccent: '#ffffff',
      error: '#ad3648', errorBg: '#ffeef1', reviewInk: '#956022', reviewBg: '#fff1d4',
      chartLearn: '#408cd4', chartReview: '#efb153',
      heroBg: '#dcefff', heroOverlay: '#89c8ff', heroText: '#264f76',
    },
  },
  {
    id: 'sakura', name: '樱花', scheme: 'light',
    colors: {
      canvas: '#fff6f8', paper: '#fffdfd', soft: '#fce3ec', subtle: '#fcf0f4', line: '#eed9e0',
      ink: '#4e2b3b', secondaryInk: '#704859', muted: '#846072',
      accent: '#aa406b', accentHover: '#902e56', onAccent: '#ffffff',
      error: '#a52e21', errorBg: '#ffede8', reviewInk: '#6a599c', reviewBg: '#f1eafa',
      chartLearn: '#cf6289', chartReview: '#9a86cb',
      heroBg: '#ffe3ec', heroOverlay: '#f4a9c4', heroText: '#763c52',
    },
  },
  {
    id: 'shici-dark', name: '拾词夜', scheme: 'dark',
    colors: {
      canvas: '#101917', paper: '#182522', soft: '#223e36', subtle: '#23332f', line: '#354b44',
      ink: '#e2efe9', secondaryInk: '#b9cec7', muted: '#a2b8b1',
      accent: '#80dabb', accentHover: '#98e9cd', onAccent: '#0a352b',
      error: '#ffaaa2', errorBg: '#422927', reviewInk: '#ffc28a', reviewBg: '#433427',
      chartLearn: '#5ec7a6', chartReview: '#f3b77d',
      heroBg: '#15372f', heroOverlay: '#102521', heroText: '#d0e7df',
    },
  },
  {
    id: 'ocean', name: '深海', scheme: 'dark',
    colors: {
      canvas: '#0b1526', paper: '#12243a', soft: '#1e3e59', subtle: '#1a3048', line: '#2b445c',
      ink: '#e2f0ff', secondaryInk: '#b3cfe6', muted: '#9ab4ce',
      accent: '#73cef7', accentHover: '#a0e1ff', onAccent: '#062a40',
      error: '#ffadb5', errorBg: '#472837', reviewInk: '#efbc86', reviewBg: '#3d3440',
      chartLearn: '#5cb8ed', chartReview: '#f2b579',
      heroBg: '#163756', heroOverlay: '#07234c', heroText: '#c2e6ff',
    },
  },
  {
    id: 'dusk', name: '暮紫', scheme: 'dark',
    colors: {
      canvas: '#191624', paper: '#262135', soft: '#41335c', subtle: '#342c45', line: '#493e60',
      ink: '#f4ecff', secondaryInk: '#d6c7e8', muted: '#baa9ce',
      accent: '#c6a4ff', accentHover: '#dbc6ff', onAccent: '#2e194c',
      error: '#ffacb7', errorBg: '#502639', reviewInk: '#f5bc93', reviewBg: '#49323c',
      chartLearn: '#b194f4', chartReview: '#f4ac87',
      heroBg: '#3c2d55', heroOverlay: '#2c1749', heroText: '#eadfff',
    },
  },
  {
    id: 'charcoal', name: '炭黑', scheme: 'dark',
    colors: {
      canvas: '#101112', paper: '#1e2022', soft: '#393631', subtle: '#2a2c2e', line: '#3c3e41',
      ink: '#f4f3ef', secondaryInk: '#d0d0ce', muted: '#b1b1af',
      accent: '#f0cb86', accentHover: '#ffe0a8', onAccent: '#34250e',
      error: '#ff9d96', errorBg: '#492725', reviewInk: '#aecbe5', reviewBg: '#273a4c',
      chartLearn: '#e1b976', chartReview: '#8fb6dc',
      heroBg: '#303030', heroOverlay: '#151515', heroText: '#e7e3da',
    },
  },
]

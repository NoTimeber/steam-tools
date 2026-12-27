// CSV 的小工具(不依赖 Vue):导出(单元格转义、拼成 Excel 能直接打开的文件、让浏览器下载)和读取。

export function csvCell(value: string): string {
	return /[",\r\n]/.test(value) ? `"${value.replace(/"/g, '""')}"` : value;
}

/** 文字列:= + - @ 开头的前面加 ',免得 Excel 当公式执行 */
export function textCell(text: string): string {
	return csvCell(/^[=+\-@\t\r]/.test(text) ? `'${text}` : text);
}

/** 带 BOM(Excel 直接打开中文不乱码),CRLF 换行 */
export function csvDocument(lines: readonly string[]): string {
	return String.fromCharCode(0xfeff) + lines.join('\r\n') + '\r\n';
}

export interface CsvRow {
	/** 这一行从文件的第几行开始(从 1 起) */
	line: number;
	cells: string[];
}

/** 拆成一行行单元格:认 BOM、CRLF / LF / CR 换行、双引号(里面可以有逗号、换行,"" 是一个引号);空行跳过,单元格不去空格 */
export function parseCsv(content: string): CsvRow[] {
	const text = content.replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n');
	const rows: CsvRow[] = [];
	let line = 1;
	let row: CsvRow = {line, cells: []};
	let cell = '';
	let quoted = false;
	const endRow = () => {
		row.cells.push(cell);
		cell = '';
		if (row.cells.some(value => value.trim())) {
			rows.push(row);
		}
	};
	for (let index = 0; index < text.length; index++) {
		const char = text[index]!;
		if (char === '\n') {
			line++;
		}
		if (quoted) {
			if (char !== '"') {
				cell += char;
			} else if (text[index + 1] === '"') {
				cell += '"';
				index++;
			} else {
				quoted = false;
			}
		} else if (char === '"' && !cell) {
			quoted = true;
		} else if (char === ',') {
			row.cells.push(cell);
			cell = '';
		} else if (char === '\n') {
			endRow();
			row = {line, cells: []};
		} else {
			cell += char;
		}
	}
	if (quoted) {
		throw new Error(`第 ${row.line} 行的双引号没有配对`);
	}
	endRow();
	return rows;
}

/** 让浏览器下载这段 CSV(只在页面里调) */
export function downloadCsv(fileName: string, content: string): void {
	const url = URL.createObjectURL(new Blob([content], {type: 'text/csv;charset=utf-8'}));
	const link = document.createElement('a');
	link.href = url;
	link.download = fileName;
	link.click();
	window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

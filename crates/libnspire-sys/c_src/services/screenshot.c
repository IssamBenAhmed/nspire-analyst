#include <stdlib.h>
#include <string.h>

#include "handle.h"
#include "error.h"
#include "data.h"
#include "packet.h"
#include "service.h"
#include "screenshot.h"

static int decode_cx_rle(const uint8_t *in, size_t in_size,
		uint8_t *out, size_t out_size, size_t group_size) {
	size_t in_off = 0, out_off = 0;

	if (group_size == 0)
		return -NSPIRE_ERR_INVALID;

	while (in_off < in_size && out_off < out_size) {
		uint8_t control = in[in_off++];
		int literal = (control >= 128);
		size_t count = literal ? (257 - (size_t)control) : ((size_t)control + 1);
		size_t block_size = literal ? (count * group_size) : group_size;

		if (in_off + block_size > in_size || out_off + count * group_size > out_size)
			return -NSPIRE_ERR_INVALID;

		if (literal) {
			memcpy(out + out_off, in + in_off, block_size);
			out_off += block_size;
		} else {
			for (size_t k = 0; k < count; k++) {
				memcpy(out + out_off, in + in_off, group_size);
				out_off += group_size;
			}
		}
		in_off += block_size;
	}

	return (out_off == out_size) ? NSPIRE_ERR_SUCCESS : -NSPIRE_ERR_INVALID;
}

int nspire_screenshot(nspire_handle_t *handle, struct nspire_image **ptr) {
	int ret;
	size_t actual = 0, got = 0, out_len, rgb_len;
	uint8_t buffer[1444], bbp = 0;
	uint8_t *tmp = NULL, *packed = NULL;
	uint16_t width = 0, height = 0;
	uint32_t size = 0;
	struct nspire_image *img = NULL;

	if (!ptr)
		return -NSPIRE_ERR_INVALID;
	*ptr = NULL;

	if ((ret = service_connect(handle, 0x4024)))
		return ret;

	if ((ret = data_write8(handle, 0x00)))
		goto end;

	if ((ret = data_read(handle, buffer, packet_max_datasize(handle), &actual)))
		goto end;

	if (actual < 15 || buffer[0] != 0x01) {
		ret = -NSPIRE_ERR_INVALPKT;
		goto end;
	}

	size = ((uint32_t)buffer[1] << 24) | ((uint32_t)buffer[2] << 16)
		| ((uint32_t)buffer[3] << 8) | (uint32_t)buffer[4];
	width = ((uint16_t)buffer[9] << 8) | (uint16_t)buffer[10];
	height = ((uint16_t)buffer[11] << 8) | (uint16_t)buffer[12];
	bbp = buffer[13];

	if ((bbp != 16 && bbp != 4) || width == 0 || width > 1024
			|| height == 0 || height > 1024 || size == 0 || size > 1024 * 1024) {
		ret = -NSPIRE_ERR_INVALPKT;
		goto end;
	}

	tmp = (uint8_t *)malloc(size);
	if (!tmp) {
		ret = -NSPIRE_ERR_NOMEM;
		goto end;
	}

	while (got < size) {
		if ((ret = data_read(handle, buffer, packet_max_datasize(handle), &actual)))
			goto end;
		if (actual < 2 || buffer[0] != 0x02) {
			ret = -NSPIRE_ERR_INVALPKT;
			goto end;
		}
		size_t chunk = actual - 1;
		if (chunk > size - got)
			chunk = size - got;
		memcpy(tmp + got, buffer + 1, chunk);
		got += chunk;
	}

	out_len = ((size_t)width * (size_t)height * (size_t)bbp) / 8;
	packed = (uint8_t *)malloc(out_len);
	if (!packed) {
		ret = -NSPIRE_ERR_NOMEM;
		goto end;
	}

	if ((ret = decode_cx_rle(tmp, size, packed, out_len, (size_t)(bbp / 4))))
		goto end;

	rgb_len = (size_t)width * (size_t)height * 3;
	img = (struct nspire_image *)malloc(sizeof(*img) + rgb_len);
	if (!img) {
		ret = -NSPIRE_ERR_NOMEM;
		goto end;
	}

	img->width = width;
	img->height = height;
	img->bbp = bbp;

	if (bbp == 16) {
		size_t pixels = (size_t)width * (size_t)height;
		for (size_t p = 0; p < pixels; p++) {
			uint16_t px = (uint16_t)packed[2 * p] | ((uint16_t)packed[2 * p + 1] << 8);
			uint8_t r = (uint8_t)(((px >> 11) & 31) * 255 / 31);
			uint8_t g = (uint8_t)(((px >> 5) & 63) * 255 / 63);
			uint8_t b = (uint8_t)((px & 31) * 255 / 31);
			img->data[3 * p] = r;
			img->data[3 * p + 1] = g;
			img->data[3 * p + 2] = b;
		}
	} else {
		for (size_t k = 0; k < out_len; k++) {
			uint8_t hi = (uint8_t)((packed[k] >> 4) * 17);
			uint8_t lo = (uint8_t)((packed[k] & 0x0F) * 17);
			img->data[6 * k] = hi;
			img->data[6 * k + 1] = hi;
			img->data[6 * k + 2] = hi;
			img->data[6 * k + 3] = lo;
			img->data[6 * k + 4] = lo;
			img->data[6 * k + 5] = lo;
		}
	}

	*ptr = img;
	ret = NSPIRE_ERR_SUCCESS;

end:
	if (packed) free(packed);
	if (tmp) free(tmp);
	service_disconnect(handle);
	return ret;
}

void nspire_image_free(struct nspire_image *ptr) {
	if (ptr)
		free(ptr);
}

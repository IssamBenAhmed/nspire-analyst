#include <inttypes.h>
#include <stddef.h>
#include <string.h>

#include "handle.h"
#include "error.h"
#include "data.h"
#include "packet.h"
#include "service.h"

int nspire_send_key(nspire_handle_t *handle, uint32_t code) {
	int ret;
	uint8_t init_pkt[4] = { 0x01, 0x00, 0x00, 0x80 };
	uint8_t ev[26];

	if (code > 0xFFFFFFu)
		return -NSPIRE_ERR_INVALID;

	if ((ret = service_connect(handle, 0x4042)))
		return ret;

	if ((ret = data_write(handle, init_pkt, sizeof(init_pkt))))
		goto end;

	memset(ev, 0, sizeof(ev));
	ev[0] = 0x00;
	ev[4] = 0x08;
	ev[5] = 0x02;
	ev[6] = (uint8_t)((code >> 16) & 0xFF);
	ev[8] = (uint8_t)((code >> 8) & 0xFF);
	ev[24] = (uint8_t)(code & 0xFF);

	ret = data_write(handle, ev, sizeof(ev));

end:
	service_disconnect(handle);
	return ret;
}

int nspire_echo(nspire_handle_t *handle, const void *in_data, size_t in_len,
		void *out_data, size_t out_max, size_t *out_len) {
	int ret;
	if (!in_data || in_len == 0 || in_len > packet_max_datasize(handle))
		return -NSPIRE_ERR_INVALID;

	if ((ret = service_connect(handle, 0x4002)))
		return ret;

	if ((ret = data_write(handle, (void *)in_data, in_len)))
		goto end;

	ret = data_read(handle, out_data, out_max, out_len);

end:
	service_disconnect(handle);
	return ret;
}

int nspire_raw_service(nspire_handle_t *handle, uint16_t sid,
		const void *tx, size_t tx_len,
		void *rx, size_t rx_max, size_t *rx_len) {
	int ret;
	if (tx_len > packet_max_datasize(handle))
		return -NSPIRE_ERR_INVALID;

	if ((ret = service_connect(handle, sid)))
		return ret;

	if (tx && tx_len > 0) {
		if ((ret = data_write(handle, (void *)tx, tx_len)))
			goto end;
	}

	if (rx && rx_max > 0) {
		ret = data_read(handle, rx, rx_max, rx_len);
	} else {
		if (rx_len)
			*rx_len = 0;
		ret = NSPIRE_ERR_SUCCESS;
	}

end:
	service_disconnect(handle);
	return ret;
}

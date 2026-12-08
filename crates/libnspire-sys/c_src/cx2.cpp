/*
 *    This file is part of libnspire.
 *
 *    libnspire is free software: you can redistribute it and/or modify
 *    it under the terms of the GNU General Public License as published by
 *    the Free Software Foundation, either version 3 of the License, or
 *    (at your option) any later version.
 *
 *    libnspire is distributed in the hope that it will be useful,
 *    but WITHOUT ANY WARRANTY; without even the implied warranty of
 *    MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 *    GNU General Public License for more details.
 *
 *    You should have received a copy of the GNU General Public License
 *    along with libnspire.  If not, see <http://www.gnu.org/licenses/>.
 */

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>

#include "endianconv.h"
#ifdef _WIN32
#include <sys/timeb.h>
#include <sys/types.h>
#include <winsock2.h>

int gettimeofday(struct timeval *t, void *timezone) {
	struct _timeb timebuffer;
	_ftime( &timebuffer );
	t->tv_sec=timebuffer.time;
	t->tv_usec=1000*timebuffer.millitm;
	return 0;
}
#define PACK( __Declaration__ ) __pragma( pack(push, 1) ) __Declaration__ __pragma( pack(pop))
#else
#include <sys/time.h>
#define PACK( __Declaration__ ) __Declaration__ __attribute__((__packed__))
#endif

#include <libusb.h>

#include "cx2.h"
extern "C" {
#include "error.h"
#include "packet.h"
}
// Windows...
#undef min

enum Address {
	AddrAll		= 0xFF,
	AddrMe		= 0xFE,
	AddrCalc	= 0x01
};

enum Service {
	AddrReqService  = 0x01,
	TimeService     = 0x02,
	EchoService     = 0x03,
	StreamService   = 0x04,
	TransmitService = 0x05,
	LoopbackService = 0x06,
	StatsService    = 0x07,
	UnknownService  = 0x08,
	AckFlag         = 0x80
};

// Big endian!
PACK(struct NNSEMessage {
	uint8_t 	misc;		// Unused?
	uint8_t		service;	// Service number. If bit 7 set, an ACK
	uint8_t     src;		// Address of the source
	uint8_t     dest;		// Address of the destination
	uint8_t     unknown;	// No idea
	uint8_t     reqAck;		// 0x1: Whether an ack is expected, 0x9: Not the first try
	uint16_t    length;		// Length of the packet, including this header
	uint16_t    seqno;		// Sequence number. Increases by one for every non-ACK packet.
	uint16_t    csum;		// Checksum. Inverse of the 16bit modular sum with carry added.
});

PACK(struct NNSEMessage_AddrReq {
	NNSEMessage hdr;
	uint8_t     code; // 00
	uint8_t     clientID[64];
});

PACK(struct NNSEMessage_AddrResp {
	NNSEMessage hdr;
	uint8_t     addr;
});

PACK(struct NNSEMessage_UnkResp {
	NNSEMessage hdr;
	uint8_t     noidea[2]; // 80 03
});

PACK(struct NNSEMessage_TimeReq {
	NNSEMessage hdr;
	uint8_t     code;
});

PACK(struct NNSEMessage_TimeResp {
	NNSEMessage hdr;
	uint8_t     noidea; // 80
	uint32_t    sec;
	uint64_t    frac;
	uint32_t    frac2;
});

static uint8_t *getPacketData(const NNSEMessage *c) {
	return ((uint8_t *)c) + sizeof(NNSEMessage);
}

static int transportEnv(const char *name, int fallback, int minimum, int maximum)
{
	const char *value = getenv(name);
	if(!value || !*value)
		return fallback;

	char *end = nullptr;
	const long parsed = strtol(value, &end, 10);
	if(!end || *end != '\0' || parsed < minimum || parsed > maximum)
		return fallback;

	return int(parsed);
}

/* Config par handle en priorite (champs>0) ; fallback getenv sinon. */
static int ackTimeoutMs(const struct nspire_handle *nsp_handle)
{
	if(nsp_handle && nsp_handle->cx2_ack_timeout_ms > 0)
		return int(nsp_handle->cx2_ack_timeout_ms);
	return transportEnv("NSPIRE_CX2_ACK_TIMEOUT_MS", 2000, 50, 60000);
}

static int handshakeTimeoutMs(const struct nspire_handle *nsp_handle)
{
	if(nsp_handle && nsp_handle->cx2_handshake_timeout_ms > 0)
		return int(nsp_handle->cx2_handshake_timeout_ms);
	return transportEnv("NSPIRE_CX2_HANDSHAKE_TIMEOUT_MS", 5000, 50, 60000);
}

static int ackAttempts(const struct nspire_handle *nsp_handle)
{
	if(nsp_handle && nsp_handle->cx2_ack_retries > 0)
		return int(nsp_handle->cx2_ack_retries);
	return transportEnv("NSPIRE_CX2_ACK_RETRIES", 4, 1, 20);
}

static int recvAttempts(const struct nspire_handle *nsp_handle)
{
	if(nsp_handle && nsp_handle->cx2_recv_retries > 0)
		return int(nsp_handle->cx2_recv_retries);
	return transportEnv("NSPIRE_CX2_RECV_RETRIES", 3, 1, 10);
}

#ifdef DEBUG
static void dumpPacket(const NNSEMessage *message)
{
	printf("Misc:   \t%02x\n", message->misc);
	printf("Service:\t%02x\n", message->service);
	printf("Dest:   \t%02x\n", message->dest);
	printf("Src:    \t%02x\n", message->src);
	printf("Unknown:\t%02x\n", message->unknown);
	printf("ReqAck: \t%02x\n", message->reqAck);
	printf("Length: \t%04x\n", ntohs(message->length));
	printf("SeqNo:  \t%04x\n", ntohs(message->seqno));
	printf("Csum:   \t%04x\n", ntohs(message->csum));

	auto datalen = ntohs(message->length) - sizeof(NNSEMessage);
	for(int i = 0; i < datalen; ++i)
		printf("%02x ", getPacketData(message)[i]);

	printf("\n");
}
#endif

static uint16_t compute_checksum(const uint8_t *data, uint32_t size)
{
	uint32_t acc = 0;

	if (size > 0)
	{
		for (uint32_t i = 0; i < size - 1; i += 2)
		{
			uint16_t cur = (((uint16_t)data[i]) << 8) | data[i + 1];
			acc += cur;
		}

		if (size & 1)
			acc += (((uint16_t)data[size - 1]) << 8);
	}

	while (acc >> 16)
		acc = (acc >> 16) + uint16_t(acc);

	return acc;
}

static bool readPacket(struct nspire_handle *nsp_handle, NNSEMessage *message, int maxlen, int timeoutMs)
{
	if(maxlen < (int)sizeof(NNSEMessage))
		return false;

	auto *handle = nsp_handle->device.dev;
	while(nsp_handle->cx2_rx_pending_size < sizeof(NNSEMessage))
	{
		int transferred = 0;
		const int capacity = (int)(NSP_CX2_RX_BUFFER_SIZE - nsp_handle->cx2_rx_pending_size);
		if(capacity <= 0)
			return false;
		const int r = libusb_bulk_transfer(
			handle,
			0x81,
			nsp_handle->cx2_rx_pending + nsp_handle->cx2_rx_pending_size,
			capacity,
			&transferred,
			timeoutMs);
		if(r < 0 && r != LIBUSB_ERROR_TIMEOUT && getenv("NSPIRE_TRACE_SERVICES"))
			fprintf(stderr, "nnse usb read err=%d (%s)\n", r, libusb_error_name(r));
		/* Compter les octets partiellement recus avant tout test de retour :
		 * sur LIBUSB_ERROR_TIMEOUT libusb peut avoir deja livre des octets,
		 * et l'endpoint les a consommes (les jetter desaligne le flux). */
		if(transferred > 0)
			nsp_handle->cx2_rx_pending_size += (size_t)transferred;
		if(r < 0 || transferred <= 0)
			return false;
	}

	NNSEMessage pendingHeader = {};
	memcpy(&pendingHeader, nsp_handle->cx2_rx_pending, sizeof(pendingHeader));
	int completeLength = ntohs(pendingHeader.length);
	/* Resynchronisation octet par octet DANS cet appel : vider tout le buffer
	 * jetterait aussi les paquets valides recus derriere l'en-tete corrompu
	 * et laisserait le flux definitivement desaligne. */
	while(completeLength < (int)sizeof(NNSEMessage)
		|| completeLength > maxlen
		|| completeLength > (int)NSP_CX2_RX_BUFFER_SIZE)
	{
		memmove(
			nsp_handle->cx2_rx_pending,
			nsp_handle->cx2_rx_pending + 1,
			nsp_handle->cx2_rx_pending_size - 1);
		nsp_handle->cx2_rx_pending_size--;
		if(nsp_handle->cx2_rx_pending_size < sizeof(NNSEMessage))
			return false;
		memcpy(&pendingHeader, nsp_handle->cx2_rx_pending, sizeof(pendingHeader));
		completeLength = ntohs(pendingHeader.length);
	}

	while(nsp_handle->cx2_rx_pending_size < (size_t)completeLength)
	{
		int transferred = 0;
		const int capacity = (int)(NSP_CX2_RX_BUFFER_SIZE - nsp_handle->cx2_rx_pending_size);
		if(capacity <= 0)
			return false;
		const int r = libusb_bulk_transfer(
			handle,
			0x81,
			nsp_handle->cx2_rx_pending + nsp_handle->cx2_rx_pending_size,
			capacity,
			&transferred,
			timeoutMs);
		if(r < 0 && r != LIBUSB_ERROR_TIMEOUT && getenv("NSPIRE_TRACE_SERVICES"))
			fprintf(stderr, "nnse usb read err=%d (%s)\n", r, libusb_error_name(r));
		if(transferred > 0)
			nsp_handle->cx2_rx_pending_size += (size_t)transferred;
		if(r < 0 || transferred <= 0)
			return false;
	}

	memcpy(message, nsp_handle->cx2_rx_pending, (size_t)completeLength);
	const size_t remaining = nsp_handle->cx2_rx_pending_size - (size_t)completeLength;
	if(remaining)
		memmove(
			nsp_handle->cx2_rx_pending,
			nsp_handle->cx2_rx_pending + completeLength,
			remaining);
	nsp_handle->cx2_rx_pending_size = remaining;

#ifdef DEBUG
	printf("Got packet:\n");
	dumpPacket(message);
#endif

	if(compute_checksum(reinterpret_cast<uint8_t*>(message), completeLength) != 0xFFFF)
		return false;

	return true;
}

static bool writePacket(libusb_device_handle *handle, NNSEMessage *message)
{
	auto length = ntohs(message->length);

	message->csum = 0;
	message->csum = htons(compute_checksum(reinterpret_cast<uint8_t*>(message), length) ^ 0xFFFF);

	if(compute_checksum(reinterpret_cast<uint8_t*>(message), length) != 0xFFFF)
		return false;

#ifdef DEBUG
	printf("Sending packet:\n");
	dumpPacket(message);
#endif

	int transferred = 0;
	int r = libusb_bulk_transfer(handle, 0x01, reinterpret_cast<unsigned char*>(message), length, &transferred, 1000);
	if((r < 0 || length != transferred) && getenv("NSPIRE_TRACE_SERVICES"))
		fprintf(stderr, "nnse usb write err=%d (%s) transferred=%d/%d\n",
			r, r < 0 ? libusb_error_name(r) : "short", transferred, (int)length);
	if(r < 0
		|| length != transferred)
		return false;

	return true;
}

static uint16_t nextSeqno()
{
	/* Graine non-nulle derivee de l'horloge : deux sessions NNSE successives
	 * (sans debrancher) ne repartent plus au meme seqno, ce qui confondait
	 * les retransmissions d'une session precedente avec celles de la
	 * nouvelle. */
	static bool seeded = false;
	static uint16_t seqno = 1;
	if(!seeded)
	{
		struct timeval tv = {};
		gettimeofday(&tv, nullptr);
		seqno = uint16_t((uint32_t(tv.tv_sec) ^ uint32_t(tv.tv_usec / 1000) ^ 0x5A3Cu) & 0xFFFFu);
		if(seqno == 0)
			seqno = 1;
		seeded = true;
	}
	return seqno++;
}

template <typename T> bool sendMessage(libusb_device_handle *handle, T &message)
{
	message.hdr.src = AddrMe;
	message.hdr.dest = AddrCalc;
	message.hdr.length = htons(sizeof(T));
	message.hdr.seqno = htons(nextSeqno());

	return writePacket(handle, &message.hdr);
}

template <typename T> T* messageCast(NNSEMessage *message)
{
	if(ntohs(message->length) < sizeof(T))
		return nullptr;

	return reinterpret_cast<T*>(message);
}

static void handlePacket(struct nspire_handle *nsp_handle, NNSEMessage *message, uint8_t **streamdata = nullptr, int *streamsize = nullptr)
{
	auto *handle = nsp_handle->device.dev;
	if(getenv("NSPIRE_TRACE_SERVICES"))
	{
		uint32_t payloadHash = 2166136261u;
		const int payloadLength = ntohs(message->length) - (int)sizeof(NNSEMessage);
		for(int i = 0; i < payloadLength; ++i)
			payloadHash = (payloadHash ^ getPacketData(message)[i]) * 16777619u;
		fprintf(
			stderr,
			"nnse service=%02x reqAck=%02x seq=%04x length=%u payload=%08x capture=%d\n",
			message->service,
			message->reqAck,
			ntohs(message->seqno),
			(unsigned)ntohs(message->length),
			payloadHash,
			streamdata ? 1 : 0);
	}

	if(message->dest != AddrMe && message->dest != AddrAll)
	{
#ifdef DEBUG
		printf("Not for me?\n");
#endif
		return;
	}

	if(message->service & AckFlag)
	{
#ifdef DEBUG
		printf("Got ack for %02x\n", ntohs(message->seqno));
#endif
		return;
	}

	if(message->reqAck & 1)
	{
		NNSEMessage ack = {};
		ack.misc = message->misc;
		ack.service = uint8_t(message->service | AckFlag);
		ack.src = message->dest;
		ack.dest = message->src;
		ack.unknown = message->unknown;
		ack.reqAck = uint8_t(message->reqAck & ~1);
		ack.length = htons(sizeof(NNSEMessage));
		ack.seqno = message->seqno;

		if(!writePacket(handle, &ack))
			printf("Failed to ack\n");
	}

	/*
	 * Bit 0x08 appears both on retries and on later packets in a physical CX II
	 * receive window. Suppress only an already delivered stream sequence.
	 * Dropping every flagged packet loses legitimate file data.
	 */
	if((message->service & ~AckFlag) == StreamService
		&& (message->reqAck & 8)
		&& nsp_handle->cx2_last_stream_seqno_valid
		&& nsp_handle->cx2_last_stream_seqno == message->seqno)
		return;

	switch(message->service & ~AckFlag)
	{
		case AddrReqService:
		{
			const NNSEMessage_AddrReq *req = messageCast<NNSEMessage_AddrReq>(message);
			if(!req || req->code != 0)
				goto drop;

#ifdef DEBUG
			printf("Got request from client %s (product id %c%c)\n", &req->clientID[12], req->clientID[10], req->clientID[11]);
#endif
/*			Sending this somehow introduces issues like the time request not
			arriving or the calc responding with yet another address request.
			// Address release request. Not sure how that works.
			NNSEMessage_AddrResp resp{};
			resp.hdr.service = message->service;
			resp.addr = AddrCalc;

			if(!sendMessage(resp))
				printf("Failed to send message\n");
*/

			NNSEMessage_AddrResp resp2 = {};
			resp2.hdr.service = message->service;
			resp2.addr = 0x80; // No idea

		    // In some cases on HW and in Firebird always after reconnecting
			// it ignores the first packet for some reason. So just send it
			// twice (the seqno doesn't really matter at this point), if it
			// receives both it'll ignore the second one.
			if(!sendMessage(handle, resp2) || !sendMessage(handle, resp2))
				printf("Failed to send message\n");

			break;
		}
		case TimeService:
		{
			const NNSEMessage_TimeReq *req = messageCast<NNSEMessage_TimeReq>(message);
			if(!req || req->code != 0)
				goto drop;

#ifdef DEBUG
			printf("Got time request\n");
#endif

			struct timeval val;
			gettimeofday(&val, nullptr);

			NNSEMessage_TimeResp resp = {};
			resp.hdr.service = message->service;
			resp.noidea = 0x80;
			resp.sec = htonl(uint32_t(val.tv_sec));
			resp.frac = 0;

			if(!sendMessage(handle, resp))
				printf("Failed to send message\n");

			nsp_handle->cx2_handshake_complete = true;
			break;
		}
		case UnknownService:
		{
			if(ntohs(message->length) != sizeof(NNSEMessage) + 1 || getPacketData(message)[0] != 0x01)
				goto drop;

#ifdef DEBUG
			printf("Got packet for unknown service\n");
#endif

			NNSEMessage_UnkResp resp = {};
			resp.hdr.service = message->service;
			resp.noidea[0] = 0x81;
			resp.noidea[1] = 0x03;

			if(!sendMessage(handle, resp))
				printf("Failed to send message\n");

			break;
		}
		case StreamService:
		{
			if(streamdata)
			{
				*streamdata = getPacketData(message);
				nsp_handle->cx2_last_stream_seqno = message->seqno;
				nsp_handle->cx2_last_stream_seqno_valid = true;
			}
			if(streamsize)
				*streamsize = ntohs(message->length) - sizeof(NNSEMessage);

			break;
		}
		default:
			printf("Unhandled service %02x\n", message->service & ~AckFlag);
	}

	return;

	drop:
	printf("Ignoring packet.\n");
}

static bool deferStreamPacket(struct nspire_handle *nsp_handle, const NNSEMessage *message)
{
	const size_t length = ntohs(message->length);
	if((message->service & ~AckFlag) != StreamService
		|| (message->service & AckFlag) != 0
		|| message->dest != AddrMe
		|| length < sizeof(NNSEMessage)
		|| length > NSP_CX2_DEFERRED_PACKET_SIZE)
		return false;

	/*
	 * Same guard as handlePacket: a retransmission of an already delivered
	 * stream sequence (reqAck bit 0x08) is NOT the response to the pending
	 * command. Deferring it would fake an implicit ACK for the command and
	 * later serve stale payload to the next packet_recv_cx2 (silent data
	 * corruption). handlePacket ACKs and drops it instead.
	 */
	if((message->reqAck & 8)
		&& nsp_handle->cx2_last_stream_seqno_valid
		&& nsp_handle->cx2_last_stream_seqno == message->seqno)
		return false;

	/*
	 * Never defer an unsolicited 0x40DE service-disconnect notification from a
	 * closed session as a fake response/ACK for a new outbound request.
	 */
	const uint8_t *inner = getPacketData(message);
	const size_t inner_len = length - sizeof(NNSEMessage);
	if(inner_len >= 10 && inner[0] == 0x54 && inner[1] == 0xFD
		&& inner[8] == 0x40 && inner[9] == 0xDE)
		return false;

	/*
	 * The calculator can send the service response before the NNSE ACK for
	 * the request that triggered it (notably the 0x04 "start file read"
	 * command). packet_send_cx2 must ACK that response, but the CSP payload
	 * belongs to the following packet_recv_cx2 call. Preserve one response
	 * instead of consuming it while waiting for the transport ACK.
	 */
	if(nsp_handle->cx2_deferred_packet_size == 0)
	{
		memcpy(nsp_handle->cx2_deferred_packet, message, length);
		nsp_handle->cx2_deferred_packet_size = length;
		return true;
	}

	NNSEMessage queuedHeader = {};
	memcpy(&queuedHeader, nsp_handle->cx2_deferred_packet, sizeof(queuedHeader));
	return queuedHeader.seqno == message->seqno;
}

static bool assureReady(struct nspire_handle *nsp_handle)
{
	if(nsp_handle->cx2_handshake_complete)
		return true;

	const int maxlen = sizeof(NNSEMessage) + 1472;
	NNSEMessage * const message = reinterpret_cast<NNSEMessage*>(malloc(maxlen));
	if(!message)
		return false;

	/*
	 * A calculator already initialized on a previous USB session emits no
	 * unsolicited AddrReq/Time anymore. Two short probes (2 x ackTimeoutMs):
	 * if a packet arrives, finish the handshake normally; if the bus stays
	 * silent, assume the device is already ready and send directly.
	 */
	bool saw_packet = false;
	for(int i = 2; i-- && !saw_packet;)
	{
		if(readPacket(nsp_handle, message, maxlen, 600))
		{
			saw_packet = true;
			handlePacket(nsp_handle, message);
		}
	}

	if(!saw_packet && !nsp_handle->cx2_handshake_complete)
	{
		if(getenv("NSPIRE_TRACE_SERVICES"))
			fprintf(stderr, "nnse assureReady: no unsolicited handshake, assuming already ready\n");
		nsp_handle->cx2_handshake_complete = true;
		free(message);
		return true;
	}

	/*
	 * Traffic exists but none of it is an AddrReq/Time handshake (e.g. stale
	 * stream retransmissions): waiting the full 10 x handshakeTimeoutMs never
	 * completes the handshake. Count non-handshake packets and fall back to
	 * "already ready" after a few of them.
	 */
	int nonhandshake = 0;
	int timeouts = 0;
	for(int i = 10; i-- && !nsp_handle->cx2_handshake_complete;)
	{
		if(!readPacket(nsp_handle, message, maxlen, 500))
		{
			if(++timeouts >= 2)
				break;
			continue;
		}
		timeouts = 0;

		const uint8_t svc = message->service & ~AckFlag;
		handlePacket(nsp_handle, message);
		if(svc != AddrReqService && svc != TimeService && ++nonhandshake >= 3)
			break;
	}

	if(!nsp_handle->cx2_handshake_complete && (nonhandshake >= 1 || timeouts >= 2))
	{
		if(getenv("NSPIRE_TRACE_SERVICES"))
			fprintf(stderr, "nnse assureReady: bus quiet or non-handshake packets, assuming already ready\n");
		nsp_handle->cx2_handshake_complete = true;
	}

	free(message);

	return nsp_handle->cx2_handshake_complete;
}

int packet_send_cx2(struct nspire_handle *nsp_handle, char *data, int size)
{
	if(!assureReady(nsp_handle))
		return -NSPIRE_ERR_BUSY;

	auto *handle = nsp_handle->device.dev;

	int len = sizeof(NNSEMessage) + size;
	NNSEMessage *msg = reinterpret_cast<NNSEMessage*>(malloc(len));
	if(!msg)
		return -NSPIRE_ERR_BUSY;

	msg->service = StreamService;
	msg->src = AddrMe;
	msg->dest = AddrCalc;
	msg->length = htons(len);
	msg->seqno = htons(nextSeqno());

	memcpy(getPacketData(msg), data, size);

	int ret = -NSPIRE_ERR_BUSY;
	const int maxlen = sizeof(NNSEMessage) + 1472;
	NNSEMessage * const message = reinterpret_cast<NNSEMessage*>(malloc(maxlen));
	if(!message)
	{
		free(msg);
		return -NSPIRE_ERR_BUSY;
	}
	bool acked = false;

	/*
	 * Upstream sent a packet once and then waited for as many as ten
	 * 60-second reads. If the calculator received the packet but usbipd
	 * dropped its ACK, no further packet could arrive and a transfer looked
	 * hung for minutes. NNSE defines reqAck bit 0x08 as "not the first
	 * try"; resend the same sequence number with that bit set and use a
	 * bounded wait for each attempt.
	 */
	for(int attempt = 0; attempt < ackAttempts(nsp_handle) && !acked; ++attempt)
	{
		msg->reqAck = uint8_t(attempt == 0 ? 0x01 : 0x09);
		if(!writePacket(handle, msg))
			continue;

		/*
		 * Usually the first read is the ACK. Permit a few address/time
		 * service packets without multiplying a missing-ACK delay by ten.
		 */
		for(int reads = 4; reads-- && !acked;)
		{
			if(!readPacket(nsp_handle, message, maxlen, ackTimeoutMs(nsp_handle)))
				break;

			const bool matchingAck = message->dest == AddrMe
				&& message->service == (StreamService | AckFlag)
				&& message->seqno == msg->seqno;
			const bool responseQueued = deferStreamPacket(nsp_handle, message);
			handlePacket(nsp_handle, message);

			if(matchingAck || responseQueued)
				acked = true;
		}
	}

	if(acked)
		ret = NSPIRE_ERR_SUCCESS;

	free(message);
	free(msg);

	return ret;
}

int packet_recv_cx2(struct nspire_handle *nsp_handle, char *data, int size)
{
	if(!assureReady(nsp_handle))
		return -NSPIRE_ERR_BUSY;

	const int maxlen = sizeof(NNSEMessage) + 1472;
	NNSEMessage * const message = reinterpret_cast<NNSEMessage*>(malloc(maxlen));
	if(!message)
		return -NSPIRE_ERR_BUSY;

	uint8_t *streamdata = nullptr;
	int streamsize = 0;
	if(nsp_handle->cx2_deferred_packet_size)
	{
		memcpy(message, nsp_handle->cx2_deferred_packet, nsp_handle->cx2_deferred_packet_size);
		nsp_handle->cx2_deferred_packet_size = 0;
		streamdata = getPacketData(message);
		streamsize = ntohs(message->length) - sizeof(NNSEMessage);
		nsp_handle->cx2_last_stream_seqno = message->seqno;
		nsp_handle->cx2_last_stream_seqno_valid = true;
	}
	int timeouts = 0;
	for(int i = recvAttempts(nsp_handle); i-- && !streamdata;)
	{
		if(!readPacket(nsp_handle, message, maxlen, ackTimeoutMs(nsp_handle)))
		{
			if(++timeouts >= 2)
				break;
			continue;
		}
		timeouts = 0;

		handlePacket(nsp_handle, message, &streamdata, &streamsize);
	}

	if(streamdata)
	{
		/* Surface un over-send (protocole) plutot que de tronquer
		 * silencieusement le .tns au milieu d'un transfert. */
		if(streamsize > size)
		{
			if(getenv("NSPIRE_TRACE_SERVICES"))
				fprintf(stderr, "nnse recv: payload %d > buffer %d\n", streamsize, size);
			free(message);
			return -NSPIRE_ERR_INVALPKT;
		}
		memcpy(data, streamdata, streamsize);
	}

	free(message);

	return streamdata ? -NSPIRE_ERR_SUCCESS : (timeouts >= 2 ? -NSPIRE_ERR_TIMEOUT : -NSPIRE_ERR_INVALPKT);
}

void cx2_drain_disconnect(struct nspire_handle *nsp_handle)
{
	if(!nsp_handle || !nsp_handle->is_cx2)
		return;

	nsp_handle->cx2_deferred_packet_size = 0;

	const int maxlen = sizeof(NNSEMessage) + 1472;
	NNSEMessage * const message = reinterpret_cast<NNSEMessage*>(malloc(maxlen));
	if(!message)
		return;

	for(int k = 0; k < 2; ++k)
	{
		if(!readPacket(nsp_handle, message, maxlen, 25))
			break;

		uint8_t *streamdata = nullptr;
		int streamsize = 0;
		handlePacket(nsp_handle, message, &streamdata, &streamsize);
		if(streamdata && streamsize >= 16
			&& streamdata[0] == 0x54 && streamdata[1] == 0xFD)
		{
			const uint16_t dst_sid = (uint16_t(streamdata[8]) << 8) | streamdata[9];
			if(dst_sid == 0x40DE)
			{
				struct packet p = {};
				p.src_sid = (uint16_t(streamdata[4]) << 8) | streamdata[5];
				p.dst_sid = 0x40DE;
				p.seq = streamdata[14];
				packet_ack(nsp_handle, p);
				break;
			}
		}
	}

	free(message);
}
